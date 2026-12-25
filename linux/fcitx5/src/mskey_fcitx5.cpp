#include "mskey_fcitx5.h"

#include <fcntl.h>
#include <poll.h>
#include <signal.h>
#include <spawn.h>
#include <sys/stat.h>
#include <sys/wait.h>
#include <time.h>
#include <unistd.h>

#include <algorithm>
#include <cctype>
#include <cerrno>
#include <cstdlib>
#include <cstring>
#include <fstream>
#include <sstream>
#include <vector>

#include <fcitx-utils/capabilityflags.h>
#include <fcitx-utils/key.h>
#include <fcitx-utils/keysym.h>
#include <fcitx-utils/log.h>
#include <fcitx-utils/misc.h>
#include <fcitx/inputcontextmanager.h>
#include <fcitx/inputmethodgroup.h>
#include <fcitx/inputmethodmanager.h>
#include <fcitx/inputpanel.h>
#include <fcitx/surroundingtext.h>
#include <fcitx/text.h>
#include <fcitx/userinterface.h>

extern char **environ;

namespace mskey {

namespace {

constexpr auto kSurroundingSettle = std::chrono::milliseconds(600);
constexpr auto kResetEcho = std::chrono::milliseconds(250);
constexpr auto kHotkeyRepeatWindow = std::chrono::milliseconds(1100);
constexpr auto kCtrlShiftTap = std::chrono::milliseconds(500);
constexpr auto kConfigCheckInterval = std::chrono::milliseconds(200);
constexpr auto kConfigRetryInterval = std::chrono::seconds(2);
constexpr auto kClipboardDeadline = std::chrono::milliseconds(300);
constexpr size_t kClipboardLimit = 1024 * 1024;
constexpr size_t kRecentWordLimit = 16;
constexpr uint8_t kUnicodeEncoding = 0;

int64_t fileMtimeNanos(const std::string &path) {
    struct stat st {};
    if (path.empty() || stat(path.c_str(), &st) != 0) {
        return -1;
    }
    return static_cast<int64_t>(st.st_mtim.tv_sec) * 1000000000LL + static_cast<int64_t>(st.st_mtim.tv_nsec);
}

std::string trimCopy(const std::string &s) {
    size_t start = 0;
    while (start < s.size() && std::isspace(static_cast<unsigned char>(s[start]))) {
        start++;
    }
    size_t end = s.size();
    while (end > start && std::isspace(static_cast<unsigned char>(s[end - 1]))) {
        end--;
    }
    return s.substr(start, end - start);
}

std::string expandHomePath(const std::string &raw) {
    std::string trimmed = trimCopy(raw);
    if (trimmed.empty()) {
        return "";
    }
    if (trimmed == "~" || trimmed.rfind("~/", 0) == 0) {
        const char *home = std::getenv("HOME");
        std::string base = home ? home : ".";
        if (trimmed.size() == 1) {
            return base;
        }
        return base + trimmed.substr(1);
    }
    return trimmed;
}

std::string configDirPath() {
    const char *xdg = std::getenv("XDG_CONFIG_HOME");
    if (xdg && xdg[0] != '\0') {
        return std::string(xdg) + "/mskey";
    }
    const char *home = std::getenv("HOME");
    return std::string(home ? home : ".") + "/.config/mskey";
}

std::string primaryConfigPath() {
    return configDirPath() + "/config.json";
}

void saveLastEscWord(MsKeyHandle *handle) {
    char *raw = mskey_last_word_for_dict(handle);
    if (!raw) {
        return;
    }
    std::string word = trimCopy(raw);
    mskey_free_string(raw);
    if (word.empty()) {
        return;
    }
    std::string path = configDirPath() + "/last_esc_word.txt";
    std::ofstream ofs(path, std::ios::trunc);
    if (ofs.is_open()) {
        ofs << word;
    }
}

bool readFileString(const std::string &path, std::string &out) {
    if (path.empty()) {
        return false;
    }
    std::ifstream ifs(path);
    if (!ifs.is_open()) {
        return false;
    }
    std::ostringstream ss;
    ss << ifs.rdbuf();
    out = ss.str();
    return !out.empty();
}

int64_t localUtcOffsetSecs() {
    time_t now = time(nullptr);
    struct tm localTm {};
    if (localtime_r(&now, &localTm) != nullptr) {
        return static_cast<int64_t>(localTm.tm_gmtoff);
    }
    return 0;
}

size_t skipJsonWs(const std::string &s, size_t i) {
    while (i < s.size() && std::isspace(static_cast<unsigned char>(s[i]))) {
        i++;
    }
    return i;
}

bool parseJsonStringAt(const std::string &s, size_t &i, std::string &out) {
    if (i >= s.size() || s[i] != '"') {
        return false;
    }
    i++;
    out.clear();
    while (i < s.size()) {
        char c = s[i++];
        if (c == '"') {
            return true;
        }
        if (c == '\\' && i < s.size()) {
            char esc = s[i++];
            switch (esc) {
            case '"': out.push_back('"'); break;
            case '\\': out.push_back('\\'); break;
            case '/': out.push_back('/'); break;
            case 'n': out.push_back('\n'); break;
            case 'r': out.push_back('\r'); break;
            case 't': out.push_back('\t'); break;
            default: out.push_back(esc); break;
            }
        } else {
            out.push_back(c);
        }
    }
    return false;
}

size_t skipJsonValue(const std::string &s, size_t i) {
    i = skipJsonWs(s, i);
    if (i >= s.size()) {
        return i;
    }
    if (s[i] == '"') {
        std::string tmp;
        parseJsonStringAt(s, i, tmp);
        return i;
    }
    if (s[i] == '{' || s[i] == '[') {
        char openCh = s[i];
        char closeCh = openCh == '{' ? '}' : ']';
        int depth = 0;
        while (i < s.size()) {
            if (s[i] == '"') {
                std::string tmp;
                parseJsonStringAt(s, i, tmp);
                continue;
            }
            if (s[i] == openCh) {
                depth++;
            } else if (s[i] == closeCh) {
                depth--;
                if (depth == 0) {
                    return i + 1;
                }
            }
            i++;
        }
        return i;
    }
    while (i < s.size() && s[i] != ',' && s[i] != '}' && s[i] != ']'
           && !std::isspace(static_cast<unsigned char>(s[i]))) {
        i++;
    }
    return i;
}

bool findTopLevelFieldValue(const std::string &jsonObj, const char *targetKey, size_t &valStart, size_t &valEnd) {
    size_t i = skipJsonWs(jsonObj, 0);
    if (i >= jsonObj.size() || jsonObj[i] != '{') {
        return false;
    }
    i++;
    while (i < jsonObj.size()) {
        i = skipJsonWs(jsonObj, i);
        if (i >= jsonObj.size() || jsonObj[i] == '}') {
            return false;
        }
        if (jsonObj[i] == ',') {
            i++;
            continue;
        }
        std::string key;
        if (!parseJsonStringAt(jsonObj, i, key)) {
            return false;
        }
        i = skipJsonWs(jsonObj, i);
        if (i >= jsonObj.size() || jsonObj[i] != ':') {
            return false;
        }
        i = skipJsonWs(jsonObj, i + 1);
        size_t end = skipJsonValue(jsonObj, i);
        if (key == targetKey) {
            valStart = i;
            valEnd = end;
            return true;
        }
        i = end;
    }
    return false;
}

bool jsonBoolField(const std::string &obj, const char *key, bool fallback) {
    size_t a = 0;
    size_t b = 0;
    if (!findTopLevelFieldValue(obj, key, a, b)) {
        return fallback;
    }
    std::string val = obj.substr(a, b - a);
    if (val == "true") {
        return true;
    }
    if (val == "false") {
        return false;
    }
    return fallback;
}

std::string jsonStrField(const std::string &obj, const char *key, const std::string &fallback) {
    size_t a = 0;
    size_t b = 0;
    if (!findTopLevelFieldValue(obj, key, a, b)) {
        return fallback;
    }
    std::string out;
    size_t cursor = a;
    if (parseJsonStringAt(obj, cursor, out)) {
        return out;
    }
    return fallback;
}

uint32_t jsonU32Field(const std::string &obj, const char *key, uint32_t fallback) {
    size_t a = 0;
    size_t b = 0;
    if (!findTopLevelFieldValue(obj, key, a, b)) {
        return fallback;
    }
    std::string raw = obj.substr(a, b - a);
    char *endPtr = nullptr;
    unsigned long parsed = std::strtoul(raw.c_str(), &endPtr, 10);
    if (endPtr == raw.c_str()) {
        return fallback;
    }
    return static_cast<uint32_t>(parsed);
}

KeyCombo parseKeyComboField(const std::string &obj, const char *key) {
    KeyCombo out;
    size_t a = 0;
    size_t b = 0;
    if (!findTopLevelFieldValue(obj, key, a, b)) {
        return out;
    }
    std::string sub = obj.substr(a, b - a);
    out.ctrl = jsonBoolField(sub, "ctrl", false);
    out.alt = jsonBoolField(sub, "alt", false);
    out.shift = jsonBoolField(sub, "shift", false);
    out.winCmd = jsonBoolField(sub, "win_cmd", false);
    out.keyCode = jsonU32Field(sub, "key_code", 0);
    return out;
}

ParsedSettings parseSettingsFromJson(const std::string &json) {
    ParsedSettings s;
    s.vietnameseEnabled = jsonBoolField(json, "vietnamese_enabled", true);
    s.usePreedit = jsonStrField(json, "mechanism", "KeyboardHook") == "KeyboardHook";
    s.macroEnabled = jsonBoolField(json, "macro_enabled", true);
    s.macroWhenEnglish = jsonBoolField(json, "macro_when_english", false);
    s.quickCapslockSwitch = jsonBoolField(json, "quick_capslock_switch", false);
    s.reeditSurroundingWord = jsonBoolField(json, "reedit_surrounding_word", true);
    s.standardKeySend = jsonBoolField(json, "standard_key_send", false);
    s.disableOnNonUsLayout = jsonBoolField(json, "disable_on_non_us_layout", true);
    s.beepOnSwitch = jsonBoolField(json, "beep_on_switch", false);
    s.showSwitchOsd = jsonBoolField(json, "show_switch_osd", false);
    s.showCaretOsd = jsonBoolField(json, "show_caret_osd", false);

    std::string holdStr = jsonStrField(json, "hold_english_key", "None");
    if (holdStr == "RightShift") {
        s.holdEnglishKey = HoldEnglishKeyMode::RightShift;
    } else if (holdStr == "LeftShift") {
        s.holdEnglishKey = HoldEnglishKeyMode::LeftShift;
    } else if (holdStr == "RightAlt") {
        s.holdEnglishKey = HoldEnglishKeyMode::RightAlt;
    } else if (holdStr == "RightCtrl") {
        s.holdEnglishKey = HoldEnglishKeyMode::RightCtrl;
    } else if (holdStr == "CapsLock") {
        s.holdEnglishKey = HoldEnglishKeyMode::CapsLock;
    } else {
        s.holdEnglishKey = HoldEnglishKeyMode::None;
    }

    std::string presetStr = jsonStrField(json, "switch_preset", "CtrlShift");
    if (presetStr == "AltZ") {
        s.switchPreset = SwitchPresetMode::AltZ;
    } else if (presetStr == "CtrlSpace") {
        s.switchPreset = SwitchPresetMode::CtrlSpace;
    } else if (presetStr == "ShiftShift") {
        s.switchPreset = SwitchPresetMode::ShiftShift;
    } else if (presetStr == "Custom") {
        s.switchPreset = SwitchPresetMode::Custom;
    } else {
        s.switchPreset = SwitchPresetMode::CtrlShift;
    }

    s.customSwitchHotkey = parseKeyComboField(json, "custom_switch_hotkey");
    s.undoLastWordHotkey = parseKeyComboField(json, "undo_last_word_hotkey");
    s.clipboardConvertHotkey = parseKeyComboField(json, "clipboard_convert_hotkey");
    s.convertSelectionHotkey = parseKeyComboField(json, "convert_selection_hotkey");
    return s;
}

void appendUtf8(std::string &out, uint32_t cp) {
    if (cp <= 0x7F) {
        out.push_back(static_cast<char>(cp));
    } else if (cp <= 0x7FF) {
        out.push_back(static_cast<char>(0xC0 | (cp >> 6)));
        out.push_back(static_cast<char>(0x80 | (cp & 0x3F)));
    } else if (cp <= 0xFFFF) {
        out.push_back(static_cast<char>(0xE0 | (cp >> 12)));
        out.push_back(static_cast<char>(0x80 | ((cp >> 6) & 0x3F)));
        out.push_back(static_cast<char>(0x80 | (cp & 0x3F)));
    } else if (cp <= 0x10FFFF) {
        out.push_back(static_cast<char>(0xF0 | (cp >> 18)));
        out.push_back(static_cast<char>(0x80 | ((cp >> 12) & 0x3F)));
        out.push_back(static_cast<char>(0x80 | ((cp >> 6) & 0x3F)));
        out.push_back(static_cast<char>(0x80 | (cp & 0x3F)));
    }
}

void eraseLastCodepoints(std::string &s, uint32_t count) {
    while (count > 0 && !s.empty()) {
        while (!s.empty() && (static_cast<unsigned char>(s.back()) & 0xC0) == 0x80) {
            s.pop_back();
        }
        if (!s.empty()) {
            s.pop_back();
        }
        count--;
    }
}

void applyReplaceToUtf8(std::string &buf, uint32_t backspaces, const char *text) {
    eraseLastCodepoints(buf, backspaces);
    if (text && text[0] != '\0') {
        buf.append(text);
    }
}

uint32_t utf8CodepointLength(const std::string &s) {
    uint32_t count = 0;
    for (unsigned char b : s) {
        if ((b & 0xC0) != 0x80) {
            count++;
        }
    }
    return count;
}

std::string utf8PrefixByCodepoints(const std::string &s, unsigned int chars) {
    unsigned int count = 0;
    size_t i = 0;
    while (i < s.size() && count < chars) {
        unsigned char b = static_cast<unsigned char>(s[i]);
        size_t step = 1;
        if ((b & 0x80) == 0) {
            step = 1;
        } else if ((b & 0xE0) == 0xC0) {
            step = 2;
        } else if ((b & 0xF0) == 0xE0) {
            step = 3;
        } else if ((b & 0xF8) == 0xF0) {
            step = 4;
        }
        if (i + step > s.size()) {
            break;
        }
        i += step;
        count++;
    }
    return s.substr(0, i);
}

std::string extractTrailingWordUtf8(const std::string &beforeCursor) {
    if (beforeCursor.empty()) {
        return "";
    }
    size_t splitAt = beforeCursor.size();
    while (splitAt > 0) {
        size_t prev = splitAt - 1;
        while (prev > 0 && (static_cast<unsigned char>(beforeCursor[prev]) & 0xC0) == 0x80) {
            prev--;
        }
        unsigned char b0 = static_cast<unsigned char>(beforeCursor[prev]);
        uint32_t cp = b0;
        if ((b0 & 0xE0) == 0xC0 && prev + 1 < splitAt) {
            cp = ((b0 & 0x1F) << 6) | (static_cast<unsigned char>(beforeCursor[prev + 1]) & 0x3F);
        } else if ((b0 & 0xF0) == 0xE0 && prev + 2 < splitAt) {
            cp = ((b0 & 0x0F) << 12)
                 | ((static_cast<unsigned char>(beforeCursor[prev + 1]) & 0x3F) << 6)
                 | (static_cast<unsigned char>(beforeCursor[prev + 2]) & 0x3F);
        } else if ((b0 & 0xF8) == 0xF0 && prev + 3 < splitAt) {
            cp = ((b0 & 0x07) << 18)
                 | ((static_cast<unsigned char>(beforeCursor[prev + 1]) & 0x3F) << 12)
                 | ((static_cast<unsigned char>(beforeCursor[prev + 2]) & 0x3F) << 6)
                 | (static_cast<unsigned char>(beforeCursor[prev + 3]) & 0x3F);
        }
        if (mskey_is_word_delimiter(cp)) {
            break;
        }
        splitAt = prev;
    }
    return beforeCursor.substr(splitAt);
}

uint32_t keySymToCodepoint(fcitx::KeySym sym) {
    if (sym == FcitxKey_KP_Space) {
        return ' ';
    }
    if (sym >= FcitxKey_KP_0 && sym <= FcitxKey_KP_9) {
        return '0' + (sym - FcitxKey_KP_0);
    }
    switch (sym) {
    case FcitxKey_KP_Add: return '+';
    case FcitxKey_KP_Subtract: return '-';
    case FcitxKey_KP_Multiply: return '*';
    case FcitxKey_KP_Divide: return '/';
    case FcitxKey_KP_Decimal: return '.';
    case FcitxKey_KP_Equal: return '=';
    default: break;
    }
    uint32_t cp = fcitx::Key::keySymToUnicode(sym);
    if (cp >= 0x20 && cp != 0x7F) {
        return cp;
    }
    return 0;
}

bool isNavigationKeySym(fcitx::KeySym sym) {
    if (sym >= FcitxKey_Home && sym <= FcitxKey_Begin) {
        return true;
    }
    return sym == FcitxKey_Delete;
}

bool isLockKeySym(fcitx::KeySym sym) {
    switch (sym) {
    case FcitxKey_Caps_Lock:
    case FcitxKey_Shift_Lock:
    case FcitxKey_Num_Lock:
    case FcitxKey_Scroll_Lock:
    case FcitxKey_ISO_Lock:
        return true;
    default:
        return false;
    }
}

bool endsWith(const std::string &text, const std::string &tail) {
    return text.size() >= tail.size() && text.compare(text.size() - tail.size(), tail.size(), tail) == 0;
}

uint32_t hotkeyKeyId(const fcitx::KeyEvent &keyEvent) {
    const fcitx::Key raw = keyEvent.rawKey();
    if (raw.code() > 0) {
        return static_cast<uint32_t>(raw.code());
    }
    return 0x80000000U | static_cast<uint32_t>(keyEvent.key().sym());
}

bool isUsLayoutName(const std::string &layout) {
    std::string base = trimCopy(layout.substr(0, layout.find_first_of("(+,-")));
    std::transform(base.begin(), base.end(), base.begin(), [](unsigned char c) {
        return static_cast<char>(std::tolower(c));
    });
    return base.empty() || base == "us" || base == "en";
}

bool isForeignModifierSym(fcitx::KeySym sym) {
    switch (sym) {
    case FcitxKey_Alt_L:
    case FcitxKey_Alt_R:
    case FcitxKey_Meta_L:
    case FcitxKey_Meta_R:
    case FcitxKey_Super_L:
    case FcitxKey_Super_R:
        return true;
    default:
        return false;
    }
}

bool matchesHoldEnglishSym(HoldEnglishKeyMode mode, fcitx::KeySym sym) {
    switch (mode) {
    case HoldEnglishKeyMode::RightShift: return sym == FcitxKey_Shift_R;
    case HoldEnglishKeyMode::LeftShift: return sym == FcitxKey_Shift_L;
    case HoldEnglishKeyMode::RightAlt: return sym == FcitxKey_Alt_R;
    case HoldEnglishKeyMode::RightCtrl: return sym == FcitxKey_Control_R;
    case HoldEnglishKeyMode::CapsLock: return sym == FcitxKey_Caps_Lock;
    case HoldEnglishKeyMode::None: default: return false;
    }
}

constexpr uint32_t kMaxVirtualKey = 0xFF;
constexpr uint32_t kUnicodeKeySym = 0x01000000;

uint32_t printedVirtualKey(uint32_t sym) {
    struct PrintedKey {
        uint32_t vk;
        uint32_t unshifted;
        uint32_t shifted;
    };
    static const PrintedKey kPrintedKeys[] = {
        {0xBA, ';', ':'},
        {0xBB, '=', '+'},
        {0xBC, ',', '<'},
        {0xBD, '-', '_'},
        {0xBE, '.', '>'},
        {0xBF, '/', '?'},
        {0xC0, '`', '~'},
        {0xDB, '[', '{'},
        {0xDC, '\\', '|'},
        {0xDD, ']', '}'},
        {0xDE, '\'', '"'},
        {'0', '0', ')'},
        {'1', '1', '!'},
        {'2', '2', '@'},
        {'3', '3', '#'},
        {'4', '4', '$'},
        {'5', '5', '%'},
        {'6', '6', '^'},
        {'7', '7', '&'},
        {'8', '8', '*'},
        {'9', '9', '('},
    };
    for (const auto &key : kPrintedKeys) {
        if (sym == key.unshifted || sym == key.shifted) {
            return key.vk;
        }
    }
    return 0;
}

uint32_t namedVirtualKey(uint32_t sym) {
    switch (sym) {
    case FcitxKey_space: case FcitxKey_KP_Space: return 0x20;
    case FcitxKey_Return: case FcitxKey_KP_Enter: return 0x0D;
    case FcitxKey_Tab: case FcitxKey_KP_Tab: case FcitxKey_ISO_Left_Tab: return 0x09;
    case FcitxKey_BackSpace: return 0x08;
    case FcitxKey_KP_Begin: return 0x0C;
    case FcitxKey_Pause: return 0x13;
    case FcitxKey_Escape: return 0x1B;
    case FcitxKey_Page_Up: case FcitxKey_KP_Page_Up: return 0x21;
    case FcitxKey_Page_Down: case FcitxKey_KP_Page_Down: return 0x22;
    case FcitxKey_End: case FcitxKey_KP_End: return 0x23;
    case FcitxKey_Home: case FcitxKey_KP_Home: return 0x24;
    case FcitxKey_Left: case FcitxKey_KP_Left: return 0x25;
    case FcitxKey_Up: case FcitxKey_KP_Up: return 0x26;
    case FcitxKey_Right: case FcitxKey_KP_Right: return 0x27;
    case FcitxKey_Down: case FcitxKey_KP_Down: return 0x28;
    case FcitxKey_Print: return 0x2C;
    case FcitxKey_Insert: case FcitxKey_KP_Insert: return 0x2D;
    case FcitxKey_Delete: case FcitxKey_KP_Delete: return 0x2E;
    case FcitxKey_Menu: return 0x5D;
    case FcitxKey_KP_Multiply: return 0x6A;
    case FcitxKey_KP_Add: return 0x6B;
    case FcitxKey_KP_Separator: return 0x6C;
    case FcitxKey_KP_Subtract: return 0x6D;
    case FcitxKey_KP_Decimal: return 0x6E;
    case FcitxKey_KP_Divide: return 0x6F;
    default: return 0;
    }
}

uint32_t hotkeyCode(uint32_t sym) {
    if (sym >= 'a' && sym <= 'z') {
        return sym - 32;
    }
    if (sym >= 'A' && sym <= 'Z') {
        return sym;
    }
    if (sym >= FcitxKey_KP_0 && sym <= FcitxKey_KP_9) {
        return 0x60 + (sym - FcitxKey_KP_0);
    }
    if (sym >= FcitxKey_F1 && sym <= FcitxKey_F24) {
        return 0x70 + (sym - FcitxKey_F1);
    }
    if (const uint32_t vk = printedVirtualKey(sym)) {
        return vk;
    }
    if (const uint32_t vk = namedVirtualKey(sym)) {
        return vk;
    }
    if (sym < 0xA0 || sym == FcitxKey_VoidSymbol) {
        return 0;
    }
    const bool isPunctuationCode = (sym >= 0xBA && sym <= 0xC0) || (sym >= 0xDB && sym <= 0xDE);
    return isPunctuationCode ? kUnicodeKeySym | sym : sym;
}

bool matchesKeyCombo(const KeyCombo &combo, fcitx::KeySym sym, fcitx::KeyStates states) {
    if (combo.keyCode == 0) {
        return false;
    }
    if (states.test(fcitx::KeyState::Ctrl) != combo.ctrl
        || states.test(fcitx::KeyState::Alt) != combo.alt
        || states.test(fcitx::KeyState::Shift) != combo.shift
        || states.test(fcitx::KeyState::Super) != combo.winCmd) {
        return false;
    }
    const uint32_t raw = static_cast<uint32_t>(sym);
    return hotkeyCode(raw) == combo.keyCode || (combo.keyCode > kMaxVirtualKey && raw == combo.keyCode);
}

void trimPartialUtf8(std::string &text) {
    size_t lead = text.size();
    size_t tail = 0;
    while (lead > 0 && tail < 4) {
        lead--;
        tail++;
        const unsigned char b = static_cast<unsigned char>(text[lead]);
        if ((b & 0xC0) == 0x80) {
            continue;
        }
        const size_t need = (b & 0x80) == 0 ? 1 : (b & 0xE0) == 0xC0 ? 2 : (b & 0xF0) == 0xE0 ? 3 : 4;
        if (tail < need) {
            text.resize(lead);
        }
        return;
    }
}

bool spawnReader(const std::vector<const char *> &args, int writeFd, pid_t &pid) {
    posix_spawn_file_actions_t actions;
    if (posix_spawn_file_actions_init(&actions) != 0) {
        return false;
    }
    posix_spawnattr_t attr;
    if (posix_spawnattr_init(&attr) != 0) {
        posix_spawn_file_actions_destroy(&actions);
        return false;
    }
    sigset_t noSignals;
    sigemptyset(&noSignals);
    sigset_t defaults;
    sigemptyset(&defaults);
    sigaddset(&defaults, SIGPIPE);
    sigaddset(&defaults, SIGTERM);
    sigaddset(&defaults, SIGINT);
    std::vector<char *> argv;
    argv.reserve(args.size() + 1);
    for (const char *arg : args) {
        argv.push_back(const_cast<char *>(arg));
    }
    argv.push_back(nullptr);
    const bool ready = posix_spawnattr_setsigmask(&attr, &noSignals) == 0
        && posix_spawnattr_setsigdefault(&attr, &defaults) == 0
        && posix_spawnattr_setflags(&attr, POSIX_SPAWN_SETSIGMASK | POSIX_SPAWN_SETSIGDEF) == 0
        && posix_spawn_file_actions_addopen(&actions, STDIN_FILENO, "/dev/null", O_RDONLY, 0) == 0
        && posix_spawn_file_actions_addopen(&actions, STDERR_FILENO, "/dev/null", O_WRONLY, 0) == 0
        && posix_spawn_file_actions_adddup2(&actions, writeFd, STDOUT_FILENO) == 0;
    const bool spawned = ready && posix_spawnp(&pid, argv[0], &actions, &attr, argv.data(), environ) == 0;
    posix_spawnattr_destroy(&attr);
    posix_spawn_file_actions_destroy(&actions);
    return spawned;
}

bool readCliOutput(
    const std::vector<const char *> &args,
    std::chrono::steady_clock::time_point deadline,
    std::string &out
) {
    out.clear();
    int fds[2];
    if (pipe2(fds, O_CLOEXEC) != 0) {
        return false;
    }
    pid_t pid = -1;
    const bool spawned = spawnReader(args, fds[1], pid);
    close(fds[1]);
    if (!spawned) {
        close(fds[0]);
        return false;
    }
    bool ended = false;
    char buf[8192];
    while (!ended && out.size() < kClipboardLimit) {
        const auto left = std::chrono::duration_cast<std::chrono::milliseconds>(
            deadline - std::chrono::steady_clock::now()).count();
        if (left <= 0) {
            break;
        }
        struct pollfd waiter {fds[0], POLLIN, 0};
        const int ready = poll(&waiter, 1, static_cast<int>(left));
        if (ready < 0 && errno == EINTR) {
            continue;
        }
        if (ready <= 0) {
            break;
        }
        const ssize_t n = read(fds[0], buf, sizeof(buf));
        if (n > 0) {
            out.append(buf, static_cast<size_t>(n));
        } else if (n == 0) {
            ended = true;
        } else if (errno != EINTR) {
            break;
        }
    }
    close(fds[0]);
    const bool full = out.size() >= kClipboardLimit;
    if (!ended) {
        kill(pid, SIGKILL);
    }
    int status = 0;
    pid_t waited = 0;
    for (;;) {
        waited = waitpid(pid, &status, ended ? WNOHANG : 0);
        if (waited < 0 && errno == EINTR) {
            continue;
        }
        if (waited != 0) {
            break;
        }
        if (std::chrono::steady_clock::now() >= deadline) {
            kill(pid, SIGKILL);
            ended = false;
            continue;
        }
        poll(nullptr, 0, 1);
    }
    if (full) {
        out.resize(kClipboardLimit);
        trimPartialUtf8(out);
        return true;
    }
    const bool succeeded = waited < 0 || (WIFEXITED(status) && WEXITSTATUS(status) == 0);
    return ended && succeeded && !out.empty();
}

std::string readClipboardText() {
    const auto deadline = std::chrono::steady_clock::now() + kClipboardDeadline;
    std::string txt;
    const char *wayland = std::getenv("WAYLAND_DISPLAY");
    if (wayland && wayland[0] != '\0' && readCliOutput({"wl-paste", "--no-newline"}, deadline, txt)) {
        return txt;
    }
    const std::vector<std::vector<const char *>> tools {
        {"xclip", "-o", "-selection", "clipboard"},
        {"xsel", "--clipboard", "--output"},
    };
    for (const auto &tool : tools) {
        if (std::chrono::steady_clock::now() >= deadline) {
            break;
        }
        if (readCliOutput(tool, deadline, txt)) {
            return txt;
        }
    }
    return "";
}

std::string normalizeConfig(const std::string &path) {
    std::string raw;
    if (!readFileString(path, raw)) {
        return "";
    }
    char *json = mskey_load_config_json(raw.c_str());
    if (!json) {
        return "";
    }
    std::string out(json);
    mskey_free_string(json);
    return out;
}

std::string loadSyncedConfig(const std::string &path, const std::string &syncPath) {
    char *json = mskey_load_synced_config_json(path.c_str(), syncPath.c_str());
    if (!json) {
        return "";
    }
    std::string out(json);
    mskey_free_string(json);
    return out;
}

void openConverter() {
    fcitx::startProcess({"mskey-linux", "--convert"});
}

bool isConfigUnusable(const std::string &path) {
    struct stat st {};
    if (stat(path.c_str(), &st) != 0) {
        return errno != ENOENT;
    }
    return (!S_ISREG(st.st_mode) || st.st_size > 0) && normalizeConfig(path).empty();
}

void notifyDefaultsInUse(const std::string &path) {
    const std::string body = "Không đọc được tệp cấu hình " + path
        + ". MS Key đang dùng cài đặt mặc định và chưa thay đổi tệp này."
          " Hãy kiểm tra quyền truy cập và nội dung của tệp.";
    fcitx::startProcess({
        "/bin/sh",
        "-c",
        "notify-send -a 'MS Key' -i mskey 'MS Key' \"$1\" 2>/dev/null"
        " || gdbus call --session --dest org.freedesktop.Notifications"
        " --object-path /org/freedesktop/Notifications"
        " --method org.freedesktop.Notifications.Notify"
        " 'MS Key' 0 mskey 'MS Key' \"$1\" '[]' '{}' 10000 >/dev/null 2>&1",
        "mskey-notice",
        body,
    });
}

void playSwitchBeep() {
    fcitx::startProcess({
        "/bin/sh",
        "-c",
        "canberra-gtk-play -i bell 2>/dev/null"
        " || pw-play /usr/share/sounds/freedesktop/stereo/bell.oga 2>/dev/null"
        " || paplay /usr/share/sounds/freedesktop/stereo/bell.oga 2>/dev/null",
    });
}

}

MsKeyState::MsKeyState() : handle(mskey_create(nullptr)) {}

MsKeyState::~MsKeyState() {
    if (handle) {
        mskey_destroy(handle);
        handle = nullptr;
    }
}

MsKeyEngine::MsKeyEngine(fcitx::Instance *instance)
    : instance_(instance),
      factory_([](fcitx::InputContext &) { return new MsKeyState(); }) {
    char *defaults = mskey_default_config_json();
    if (defaults) {
        configJson_ = defaults;
        mskey_free_string(defaults);
        settings_ = parseSettingsFromJson(configJson_);
    }
    refreshConfig(true);
    instance_->inputContextManager().registerProperty("mskeyState", &factory_);
    surroundingWatcher_ = instance_->watchEvent(
        fcitx::EventType::InputContextSurroundingTextUpdated,
        fcitx::EventWatcherPhase::Default,
        [this](fcitx::Event &event) {
            auto &icEvent = static_cast<fcitx::InputContextEvent &>(event);
            auto *ic = icEvent.inputContext();
            if (!ic) {
                return;
            }
            auto *state = ic->propertyFor(&factory_);
            if (!state || !state->active || !state->handle) {
                return;
            }
            if (echoesPending(state)) {
                state->suppressSurroundingCount--;
                const auto &sur = ic->surroundingText();
                if (sur.isValid() && !state->expectedTail.empty()
                    && endsWith(utf8PrefixByCodepoints(sur.text(), sur.cursor()), state->expectedTail)) {
                    forgetEchoes(state);
                    return;
                }
                if (state->suppressSurroundingCount > 0 || !sur.isValid() || state->expectedTail.empty()) {
                    return;
                }
                forgetEchoes(state);
            }
            if (!state->preedit.empty() || !settings_.reeditSurroundingWord) {
                state->surroundingPending = false;
                return;
            }
            surroundingTextUpdated(ic, state);
        });
}

std::string MsKeyEngine::currentWord(MsKeyState *state) {
    char *raw = mskey_current_word(state->handle);
    if (!raw) {
        return "";
    }
    std::string word(raw);
    mskey_free_string(raw);
    return word;
}

bool MsKeyEngine::echoesPending(MsKeyState *state) {
    if (state->suppressSurroundingCount > 0 && std::chrono::steady_clock::now() >= state->suppressUntil) {
        forgetEchoes(state);
    }
    return state->suppressSurroundingCount > 0;
}

void MsKeyEngine::expectEcho(MsKeyState *state, const std::string &tail) {
    state->suppressSurroundingCount++;
    state->suppressUntil = std::chrono::steady_clock::now() + kSurroundingSettle;
    state->expectedTail = tail;
}

void MsKeyEngine::forgetEchoes(MsKeyState *state) {
    state->suppressSurroundingCount = 0;
    state->expectedTail.clear();
}

void MsKeyEngine::forgetHydratedWord(MsKeyState *state) {
    state->hydratedWord.clear();
    state->hydratedLen = 0;
}

bool MsKeyEngine::usesPreedit(fcitx::InputContext *ic) const {
    return settings_.usePreedit && ic->capabilityFlags().test(fcitx::CapabilityFlag::Preedit);
}

bool MsKeyEngine::hasSelection(fcitx::InputContext *ic) const {
    if (!ic->capabilityFlags().test(fcitx::CapabilityFlag::SurroundingText)) {
        return false;
    }
    const auto &sur = ic->surroundingText();
    return sur.isValid() && sur.anchor() != sur.cursor();
}

void MsKeyEngine::forgetOldWords(MsKeyState *state) {
    const auto now = std::chrono::steady_clock::now();
    while (!state->recentWords.empty() && now - state->recentWords.front().second >= kSurroundingSettle) {
        state->recentWords.pop_front();
    }
}

void MsKeyEngine::caretLeftTypedWord(MsKeyState *state) {
    state->recentWords.clear();
    state->hasTypingKey = false;
    state->hasBackspaceEcho = false;
    state->surroundingPending = false;
}

bool MsKeyEngine::surroundingWordDiffers(fcitx::InputContext *ic, MsKeyState *state, std::string &tail) {
    if (!ic->capabilityFlags().test(fcitx::CapabilityFlag::SurroundingText)
        || !ic->surroundingText().isValid()) {
        return false;
    }
    const auto &sur = ic->surroundingText();
    tail = extractTrailingWordUtf8(utf8PrefixByCodepoints(sur.text(), std::min(sur.cursor(), sur.anchor())));
    return tail != currentWord(state);
}

void MsKeyEngine::surroundingTextUpdated(fcitx::InputContext *ic, MsKeyState *state) {
    std::string tail;
    if (!surroundingWordDiffers(ic, state, tail)) {
        state->surroundingPending = false;
        if (state->hydratedLen > 0 && hasSelection(ic)) {
            hydrateFromSurrounding(ic, state);
        }
        return;
    }
    forgetOldWords(state);
    for (const auto &entry : state->recentWords) {
        if (entry.first.compare(0, tail.size(), tail) == 0) {
            state->surroundingPending = true;
            return;
        }
    }
    hydrateFromSurrounding(ic, state);
}

void MsKeyEngine::refreshConfig(bool force) {
    const auto now = std::chrono::steady_clock::now();
    if (!force && now < nextConfigCheck_) {
        return;
    }
    nextConfigCheck_ = now + kConfigCheckInterval;

    const std::string primary = primaryConfigPath();
    const int64_t primaryMtime = fileMtimeNanos(primary);
    if (configSeen_ && primaryMtime == primaryMtimeNs_ && fileMtimeNanos(syncPath_) == syncMtimeNs_
        && (!configRejected_ || now < configRetryAt_)) {
        return;
    }

    std::string local = normalizeConfig(primary);
    bool rejected = primaryMtime >= 0 && local.empty();
    if (!local.empty()) {
        syncPath_ = expandHomePath(jsonStrField(local, "sync_config_path", ""));
        if (syncPath_ == primary) {
            syncPath_.clear();
        }
    } else if (primaryMtime < 0) {
        syncPath_.clear();
    }
    const int64_t syncMtime = fileMtimeNanos(syncPath_);
    std::string chosen;
    if (syncMtime >= 0) {
        chosen = local.empty() ? normalizeConfig(syncPath_) : loadSyncedConfig(primary, syncPath_);
        rejected = rejected || chosen.empty();
    }
    if (chosen.empty()) {
        chosen = std::move(local);
    }
    if (rejected && !configRejected_) {
        FCITX_WARN() << "MS Key: an unreadable configuration file was skipped (" << primary
                     << (syncPath_.empty() ? "" : ", ") << syncPath_ << ")";
    }
    if (!configSeen_ && isConfigUnusable(primary)) {
        notifyDefaultsInUse(primary);
    }
    configSeen_ = true;
    configRejected_ = rejected;
    configRetryAt_ = now + kConfigRetryInterval;
    primaryMtimeNs_ = primaryMtime;
    syncMtimeNs_ = syncMtime;
    if (chosen.empty()) {
        return;
    }
    if (chosen != configJson_) {
        configJson_ = std::move(chosen);
        settings_ = parseSettingsFromJson(configJson_);
        configGeneration_++;
    }
    if (settings_.vietnameseEnabled != savedVietnamese_) {
        savedVietnamese_ = settings_.vietnameseEnabled;
        vietnamese_ = savedVietnamese_;
    }
}

void MsKeyEngine::syncState(fcitx::InputContext *ic, MsKeyState *state) {
    const bool wasEnabled = mskey_is_enabled(state->handle);
    if (state->configGeneration != configGeneration_) {
        state->configGeneration = configGeneration_;
        mskey_set_clock_offset(state->handle, localUtcOffsetSecs());
        if (!mskey_set_config_json(state->handle, configJson_.c_str())) {
            FCITX_WARN() << "MS Key: the configuration could not be applied";
        }
    }
    if (wasEnabled != vietnamese_ || mskey_is_enabled(state->handle) != vietnamese_) {
        flushPreedit(ic, state);
        forgetHydratedWord(state);
        mskey_set_enabled(state->handle, vietnamese_);
    }
}

void MsKeyEngine::toggleVietnamese(fcitx::InputContext *ic, MsKeyState *state) {
    flushPreedit(ic, state);
    forgetHydratedWord(state);
    vietnamese_ = !vietnamese_;
    mskey_set_enabled(state->handle, vietnamese_);
    const std::string primary = primaryConfigPath();
    if (mskey_save_vietnamese_enabled(primary.c_str(), syncPath_.c_str(), vietnamese_)) {
        savedVietnamese_ = vietnamese_;
    } else {
        FCITX_WARN() << "MS Key: the input mode could not be saved to " << primary;
    }
    ic->updateUserInterface(fcitx::UserInterfaceComponent::StatusArea);
    if (settings_.beepOnSwitch) {
        playSwitchBeep();
    }
    if (settings_.showSwitchOsd || settings_.showCaretOsd) {
        instance_->showInputMethodInformation(ic);
    }
}

void MsKeyEngine::convertSelection(fcitx::InputContext *ic, MsKeyState *state) {
    flushPreedit(ic, state);
    forgetHydratedWord(state);
    mskey_reset_word(state->handle);
    const std::string source = hasSelection(ic) ? ic->surroundingText().selectedText() : "";
    if (trimCopy(source).empty()) {
        openConverter();
        return;
    }
    char *raw = mskey_convert_with_encoding(
        source.c_str(), mskey_detect_charset(source.c_str()), kUnicodeEncoding, 0);
    if (!raw) {
        openConverter();
        return;
    }
    const std::string converted(raw);
    mskey_free_string(raw);
    if (converted != source) {
        expectEcho(state, converted);
        ic->commitString(converted);
    }
}

bool MsKeyEngine::isUsLayout(const fcitx::InputMethodEntry &entry) const {
    const auto &group = instance_->inputMethodManager().currentGroup();
    const std::string &own = group.layoutFor(entry.uniqueName());
    return isUsLayoutName(own.empty() ? group.defaultLayout() : own);
}

void MsKeyEngine::hydrateFromSurrounding(fcitx::InputContext *ic, MsKeyState *state) {
    if (!ic || !state || !state->handle || !settings_.reeditSurroundingWord) {
        return;
    }
    if (!ic->capabilityFlags().test(fcitx::CapabilityFlag::SurroundingText)
        || !ic->surroundingText().isValid()) {
        return;
    }
    state->surroundingPending = false;
    if (hasSelection(ic)) {
        forgetHydratedWord(state);
        mskey_reset_word(state->handle);
        return;
    }
    const auto &sur = ic->surroundingText();
    mskey_hydrate_word(state->handle, utf8PrefixByCodepoints(sur.text(), sur.cursor()).c_str());
    state->hydratedWord = currentWord(state);
    state->hydratedLen = utf8CodepointLength(state->hydratedWord);
}

void MsKeyEngine::updateClientPreedit(fcitx::InputContext *ic, MsKeyState *state) {
    auto &panel = ic->inputPanel();
    panel.reset();
    if (!state->preedit.empty()) {
        fcitx::Text pre(state->preedit, fcitx::TextFormatFlag::Underline);
        pre.setCursor(static_cast<int>(state->preedit.size()));
        if (ic->capabilityFlags().test(fcitx::CapabilityFlag::Preedit)) {
            panel.setClientPreedit(pre);
        } else {
            panel.setPreedit(pre);
            ic->updateUserInterface(fcitx::UserInterfaceComponent::InputPanel);
        }
    } else {
        ic->updateUserInterface(fcitx::UserInterfaceComponent::InputPanel);
    }
    ic->updatePreedit();
}

void MsKeyEngine::flushPreedit(fcitx::InputContext *ic, MsKeyState *state) {
    if (!state->preedit.empty()) {
        std::string text = std::move(state->preedit);
        state->preedit.clear();
        updateClientPreedit(ic, state);
        expectEcho(state, text);
        ic->commitString(text);
    }
}

void MsKeyEngine::dropPreedit(fcitx::InputContext *ic, MsKeyState *state) {
    if (!state->preedit.empty()) {
        state->preedit.clear();
        updateClientPreedit(ic, state);
    }
}

void MsKeyEngine::deleteBeforeCursor(fcitx::InputContext *ic, MsKeyState *state, uint32_t count) {
    if (count == 0) {
        return;
    }
    if (!settings_.standardKeySend && ic->capabilityFlags().test(fcitx::CapabilityFlag::SurroundingText)) {
        expectEcho(state, currentWord(state));
        ic->deleteSurroundingText(-static_cast<int>(count), count);
        return;
    }
    for (uint32_t i = 0; i < count; i++) {
        ic->forwardKey(fcitx::Key(FcitxKey_BackSpace));
    }
}

void MsKeyEngine::commitDirectReplace(
    fcitx::InputContext *ic,
    MsKeyState *state,
    uint32_t backspaces,
    const std::string &text
) {
    deleteBeforeCursor(ic, state, backspaces);
    if (!text.empty()) {
        const std::string word = currentWord(state);
        expectEcho(state, word.empty() ? text : word);
        ic->commitString(text);
    }
}

void MsKeyEngine::composeWord(
    fcitx::InputContext *ic,
    MsKeyState *state,
    uint32_t backspaces,
    const std::string &text
) {
    const uint32_t composed = utf8CodepointLength(state->preedit);
    if (backspaces > composed) {
        deleteBeforeCursor(ic, state, backspaces - composed);
    }
    applyReplaceToUtf8(state->preedit, backspaces, text.c_str());
    if (currentWord(state).empty()) {
        flushPreedit(ic, state);
        forwardPendingCursorLeft(ic, state->handle);
    } else {
        updateClientPreedit(ic, state);
    }
}

void MsKeyEngine::forwardPendingCursorLeft(fcitx::InputContext *ic, MsKeyHandle *handle) {
    uint32_t steps = mskey_take_pending_cursor_left(handle);
    for (uint32_t i = 0; i < steps; i++) {
        ic->forwardKey(fcitx::Key(FcitxKey_Left));
    }
}

void MsKeyEngine::resetHotkeyTracker(MsKeyState *state) {
    state->ctrlShiftPrimed = false;
    state->ctrlShiftTainted = false;
    state->shiftTainted = false;
    state->shiftHeldForTap = false;
    state->hasLastShiftTap = false;
}

void MsKeyEngine::clearComposition(fcitx::InputContext *ic, MsKeyState *state) {
    dropPreedit(ic, state);
    forgetHydratedWord(state);
    forgetEchoes(state);
    state->holdEnglishActive = false;
    caretLeftTypedWord(state);
    resetHotkeyTracker(state);
    mskey_set_temporary_english(state->handle, false);
    mskey_reset_all(state->handle);
}

bool MsKeyEngine::isRepeatedHotkey(const fcitx::KeyEvent &keyEvent, MsKeyState *state) {
    const auto now = std::chrono::steady_clock::now();
    if (!state->hasHeldHotkey || state->heldHotkey != hotkeyKeyId(keyEvent)
        || now - state->heldHotkeyAt > kHotkeyRepeatWindow) {
        return false;
    }
    state->heldHotkeyAt = now;
    return true;
}

void MsKeyEngine::holdHotkey(fcitx::KeyEvent &keyEvent, MsKeyState *state) {
    state->hasHeldHotkey = true;
    state->heldHotkey = hotkeyKeyId(keyEvent);
    state->heldHotkeyAt = std::chrono::steady_clock::now();
    keyEvent.filterAndAccept();
}

void MsKeyEngine::releaseHotkey(const fcitx::KeyEvent &keyEvent, MsKeyState *state) {
    if (state->hasHeldHotkey && state->heldHotkey == hotkeyKeyId(keyEvent)) {
        state->hasHeldHotkey = false;
    }
}

bool MsKeyEngine::handleUndoHotkey(fcitx::InputContext *ic, MsKeyState *state) {
    MsKeyAction act = mskey_toggle_last_committed_word(state->handle);
    if (act.kind != 1) {
        mskey_free_action(act);
        return false;
    }
    std::string text = act.text ? act.text : "";
    uint32_t bs = act.backspaces;
    mskey_free_action(act);
    if (!state->preedit.empty()) {
        applyReplaceToUtf8(state->preedit, bs, text.c_str());
        updateClientPreedit(ic, state);
    } else {
        forgetHydratedWord(state);
        commitDirectReplace(ic, state, bs, text);
    }
    forwardPendingCursorLeft(ic, state->handle);
    return true;
}

void MsKeyEngine::activate(const fcitx::InputMethodEntry &, fcitx::InputContextEvent &event) {
    auto *ic = event.inputContext();
    if (!ic) {
        return;
    }
    auto *state = ic->propertyFor(&factory_);
    if (!state || !state->handle) {
        return;
    }
    state->active = true;
    state->preedit.clear();
    updateClientPreedit(ic, state);
    clearComposition(ic, state);
    refreshConfig(true);
    syncState(ic, state);
    mskey_set_clock_offset(state->handle, localUtcOffsetSecs());
    hydrateFromSurrounding(ic, state);
    if (settings_.showCaretOsd) {
        instance_->showInputMethodInformation(ic);
    }
}

void MsKeyEngine::deactivate(const fcitx::InputMethodEntry &, fcitx::InputContextEvent &event) {
    auto *ic = event.inputContext();
    auto *state = ic ? ic->propertyFor(&factory_) : nullptr;
    if (!state || !state->handle) {
        return;
    }
    if (event.type() == fcitx::EventType::InputContextSwitchInputMethod) {
        flushPreedit(ic, state);
    }
    clearComposition(ic, state);
    state->active = false;
}

void MsKeyEngine::reset(const fcitx::InputMethodEntry &, fcitx::InputContextEvent &event) {
    auto *ic = event.inputContext();
    auto *state = ic ? ic->propertyFor(&factory_) : nullptr;
    if (!state || !state->handle) {
        return;
    }
    if (state->preedit.empty() && state->hasBackspaceEcho
        && std::chrono::steady_clock::now() < state->backspaceEchoUntil) {
        return;
    }
    clearComposition(ic, state);
}

std::string MsKeyEngine::subMode(const fcitx::InputMethodEntry &, fcitx::InputContext &inputContext) {
    auto *state = inputContext.propertyFor(&factory_);
    if (!state || !state->handle || state->holdEnglishActive) {
        return "E";
    }
    return vietnamese_ ? "V" : "E";
}

void MsKeyEngine::keyEvent(const fcitx::InputMethodEntry &entry, fcitx::KeyEvent &keyEvent) {
    auto *ic = keyEvent.inputContext();
    auto *state = ic ? ic->propertyFor(&factory_) : nullptr;
    const fcitx::Key pressed = keyEvent.key();
    const bool groupShift = pressed.sym() == FcitxKey_ISO_Next_Group || pressed.sym() == FcitxKey_ISO_Prev_Group;
    if (!state || !state->handle || keyEvent.isRelease() || pressed.isModifier() || groupShift
        || isLockKeySym(pressed.sym())) {
        handleKeyEvent(entry, keyEvent);
        return;
    }
    const bool shortcut = pressed.states().testAny(fcitx::KeyStates{
        fcitx::KeyState::Ctrl,
        fcitx::KeyState::Alt,
        fcitx::KeyState::Super,
    });
    const bool backspace = pressed.sym() == FcitxKey_BackSpace;
    const bool typing = !shortcut && (backspace || keySymToCodepoint(pressed.sym()) != 0);
    const auto now = std::chrono::steady_clock::now();
    forgetOldWords(state);
    const bool typedJustNow = state->hasTypingKey && now - state->lastTypingKeyAt < kSurroundingSettle;
    if (state->surroundingPending && state->recentWords.empty() && !typedJustNow) {
        state->surroundingPending = false;
        std::string tail;
        if (state->preedit.empty() && !echoesPending(state)
            && settings_.reeditSurroundingWord && surroundingWordDiffers(ic, state, tail)) {
            hydrateFromSurrounding(ic, state);
        }
    }
    if (state->hydratedLen > 0 && hasSelection(ic)) {
        forgetHydratedWord(state);
        mskey_reset_word(state->handle);
    }
    if (typing) {
        if (state->preedit.empty()) {
            if (state->recentWords.size() >= kRecentWordLimit) {
                state->recentWords.pop_front();
            }
            state->recentWords.emplace_back(currentWord(state), now);
        }
        state->lastTypingKeyAt = now;
        state->hasTypingKey = true;
    }
    state->hasBackspaceEcho = false;
    handleKeyEvent(entry, keyEvent);
    if (!typing) {
        caretLeftTypedWord(state);
    } else if (backspace && !keyEvent.accepted()) {
        state->backspaceEchoUntil = std::chrono::steady_clock::now() + kResetEcho;
        state->hasBackspaceEcho = true;
    }
}

void MsKeyEngine::handleKeyEvent(const fcitx::InputMethodEntry &entry, fcitx::KeyEvent &keyEvent) {
    auto *ic = keyEvent.inputContext();
    if (!ic) {
        return;
    }
    auto *state = ic->propertyFor(&factory_);
    if (!state || !state->handle) {
        return;
    }
    refreshConfig(false);
    syncState(ic, state);

    const bool isRelease = keyEvent.isRelease();
    const fcitx::Key key = keyEvent.key();
    const fcitx::KeySym sym = key.sym();
    const fcitx::KeyStates states = key.states();

    if (matchesHoldEnglishSym(settings_.holdEnglishKey, sym)) {
        if (!isRelease) {
            if (!state->holdEnglishActive) {
                state->holdEnglishActive = true;
                flushPreedit(ic, state);
                forgetHydratedWord(state);
                mskey_set_temporary_english(state->handle, true);
                if (settings_.showCaretOsd) {
                    instance_->showInputMethodInformation(ic);
                }
            }
        } else if (state->holdEnglishActive) {
            state->holdEnglishActive = false;
            mskey_set_temporary_english(state->handle, false);
            if (settings_.showCaretOsd) {
                instance_->showInputMethodInformation(ic);
            }
        }
        return;
    }

    if (settings_.quickCapslockSwitch && !isRelease && sym == FcitxKey_Caps_Lock
        && settings_.holdEnglishKey != HoldEnglishKeyMode::CapsLock
        && !states.testAny(fcitx::KeyStates{
            fcitx::KeyState::Ctrl,
            fcitx::KeyState::Alt,
            fcitx::KeyState::Super,
            fcitx::KeyState::Shift,
        })) {
        resetHotkeyTracker(state);
        if (!isRepeatedHotkey(keyEvent, state)) {
            toggleVietnamese(ic, state);
        }
        holdHotkey(keyEvent, state);
        return;
    }

    const bool isCtrlSym = (sym == FcitxKey_Control_L || sym == FcitxKey_Control_R);
    const bool isShiftSym = (sym == FcitxKey_Shift_L || sym == FcitxKey_Shift_R);
    const bool isGroupShift = (sym == FcitxKey_ISO_Next_Group || sym == FcitxKey_ISO_Prev_Group);
    if (key.isModifier() || isGroupShift || isLockKeySym(sym)) {
        if (isRelease) {
            releaseHotkey(keyEvent, state);
        } else {
            state->hasHeldHotkey = false;
        }
        if (settings_.switchPreset == SwitchPresetMode::CtrlShift) {
            const auto now = std::chrono::steady_clock::now();
            const bool ownKey = isCtrlSym || isShiftSym || isGroupShift;
            const bool ctrlHeld = isCtrlSym ? !isRelease : states.test(fcitx::KeyState::Ctrl);
            const bool shiftHeld = isShiftSym || isGroupShift ? !isRelease : states.test(fcitx::KeyState::Shift);
            const bool foreignHeld = states.testAny(fcitx::KeyStates{fcitx::KeyState::Alt, fcitx::KeyState::Super})
                || (!isRelease && isForeignModifierSym(sym));
            const bool tapped = isRelease && ownKey && !foreignHeld && state->ctrlShiftPrimed
                && now - state->ctrlShiftPrimedAt <= kCtrlShiftTap;
            if (foreignHeld) {
                state->ctrlShiftPrimed = false;
                state->ctrlShiftTainted = true;
            } else if (!isRelease && ctrlHeld && shiftHeld) {
                if (!state->ctrlShiftPrimed && !state->ctrlShiftTainted) {
                    state->ctrlShiftPrimed = true;
                    state->ctrlShiftPrimedAt = now;
                }
            } else if (isRelease && ownKey) {
                state->ctrlShiftPrimed = false;
            }
            if (!ctrlHeld && !shiftHeld) {
                state->ctrlShiftPrimed = false;
                state->ctrlShiftTainted = false;
            }
            if (tapped) {
                toggleVietnamese(ic, state);
            }
        } else if (settings_.switchPreset == SwitchPresetMode::ShiftShift && isShiftSym) {
            auto now = std::chrono::steady_clock::now();
            bool otherMods = states.testAny(fcitx::KeyStates{
                fcitx::KeyState::Ctrl,
                fcitx::KeyState::Alt,
                fcitx::KeyState::Super,
            });
            if (!isRelease) {
                if (otherMods) {
                    state->shiftTainted = true;
                    state->shiftHeldForTap = false;
                    state->hasLastShiftTap = false;
                } else if (!state->shiftHeldForTap) {
                    state->shiftHeldForTap = true;
                    state->shiftPressAt = now;
                    state->shiftTainted = false;
                }
            } else {
                auto elapsedMs = std::chrono::duration_cast<std::chrono::milliseconds>(now - state->shiftPressAt).count();
                bool valid = !state->shiftTainted && !otherMods && state->shiftHeldForTap && elapsedMs <= 350;
                state->shiftHeldForTap = false;
                state->shiftTainted = false;
                if (valid) {
                    auto sincePrevMs = std::chrono::duration_cast<std::chrono::milliseconds>(now - state->lastShiftTapAt).count();
                    if (state->hasLastShiftTap && sincePrevMs <= 400) {
                        state->hasLastShiftTap = false;
                        toggleVietnamese(ic, state);
                    } else {
                        state->lastShiftTapAt = now;
                        state->hasLastShiftTap = true;
                    }
                } else {
                    state->hasLastShiftTap = false;
                }
            }
        } else if (settings_.switchPreset == SwitchPresetMode::ShiftShift) {
            state->shiftHeldForTap = false;
            state->hasLastShiftTap = false;
            state->shiftTainted = !isRelease;
        }
        return;
    }

    state->ctrlShiftPrimed = false;
    state->shiftHeldForTap = false;
    state->hasLastShiftTap = false;
    state->shiftTainted = !isRelease;
    if (isRelease) {
        releaseHotkey(keyEvent, state);
        return;
    }
    if (isRepeatedHotkey(keyEvent, state)) {
        keyEvent.filterAndAccept();
        return;
    }
    state->hasHeldHotkey = false;

    const fcitx::KeySym rawSym = keyEvent.rawKey().sym();
    const fcitx::KeyStates rawStates = keyEvent.rawKey().states();
    if ((settings_.switchPreset == SwitchPresetMode::AltZ
         && states.test(fcitx::KeyState::Alt)
         && !states.testAny(fcitx::KeyStates{fcitx::KeyState::Ctrl, fcitx::KeyState::Shift, fcitx::KeyState::Super})
         && (sym == 'z' || sym == 'Z'))
        || (settings_.switchPreset == SwitchPresetMode::CtrlSpace
            && states.test(fcitx::KeyState::Ctrl)
            && !states.testAny(fcitx::KeyStates{fcitx::KeyState::Alt, fcitx::KeyState::Shift, fcitx::KeyState::Super})
            && (sym == FcitxKey_space || sym == FcitxKey_KP_Space))
        || (settings_.switchPreset == SwitchPresetMode::Custom
            && matchesKeyCombo(settings_.customSwitchHotkey, rawSym, rawStates))) {
        toggleVietnamese(ic, state);
        holdHotkey(keyEvent, state);
        return;
    }
    if (matchesKeyCombo(settings_.clipboardConvertHotkey, rawSym, rawStates)) {
        openConverter();
        holdHotkey(keyEvent, state);
        return;
    }
    if (matchesKeyCombo(settings_.undoLastWordHotkey, rawSym, rawStates) && handleUndoHotkey(ic, state)) {
        holdHotkey(keyEvent, state);
        return;
    }
    if (matchesKeyCombo(settings_.convertSelectionHotkey, rawSym, rawStates)) {
        convertSelection(ic, state);
        holdHotkey(keyEvent, state);
        return;
    }

    if (settings_.disableOnNonUsLayout && !isUsLayout(entry)) {
        flushPreedit(ic, state);
        forgetHydratedWord(state);
        mskey_reset_word(state->handle);
        return;
    }

    if (states.testAny(fcitx::KeyStates{fcitx::KeyState::Ctrl, fcitx::KeyState::Alt, fcitx::KeyState::Super})) {
        flushPreedit(ic, state);
        forgetHydratedWord(state);
        mskey_reset_word(state->handle);
        return;
    }

    const bool usePreedit = usesPreedit(ic);
    if (!usePreedit && !state->preedit.empty()) {
        flushPreedit(ic, state);
        mskey_reset_word(state->handle);
    }

    if (sym == FcitxKey_Escape) {
        forgetHydratedWord(state);
        if (usePreedit && !state->preedit.empty()) {
            MsKeyAction act = mskey_process_escape(state->handle);
            if (act.kind == 1) {
                saveLastEscWord(state->handle);
                applyReplaceToUtf8(state->preedit, act.backspaces, act.text);
                flushPreedit(ic, state);
                if (ic->capabilityFlags().test(fcitx::CapabilityFlag::SurroundingText)) {
                    state->hydratedWord = currentWord(state);
                    state->hydratedLen = utf8CodepointLength(state->hydratedWord);
                }
                forwardPendingCursorLeft(ic, state->handle);
                mskey_free_action(act);
                keyEvent.filterAndAccept();
                return;
            }
            mskey_free_action(act);
            flushPreedit(ic, state);
            mskey_reset_word(state->handle);
            return;
        }
        MsKeyAction act = mskey_process_escape(state->handle);
        if (act.kind == 1) {
            saveLastEscWord(state->handle);
            std::string text = act.text ? act.text : "";
            commitDirectReplace(ic, state, act.backspaces, text);
            forwardPendingCursorLeft(ic, state->handle);
            mskey_free_action(act);
            keyEvent.filterAndAccept();
            return;
        }
        mskey_free_action(act);
        mskey_reset_word(state->handle);
        return;
    }

    if (sym == FcitxKey_BackSpace) {
        if (usePreedit && !state->preedit.empty()) {
            MsKeyAction act = mskey_process_backspace(state->handle);
            if (act.kind == 1) {
                applyReplaceToUtf8(state->preedit, act.backspaces, act.text);
            } else {
                eraseLastCodepoints(state->preedit, 1);
            }
            mskey_free_action(act);
            updateClientPreedit(ic, state);
            keyEvent.filterAndAccept();
            return;
        }
        if (usePreedit && state->hydratedLen == 0) {
            mskey_step_back_delimiter(state->handle);
            return;
        }
        MsKeyAction act = mskey_process_backspace(state->handle);
        if (act.kind == 1) {
            const bool keepHydrated = usePreedit && state->hydratedLen > 0;
            forgetHydratedWord(state);
            std::string text = act.text ? act.text : "";
            commitDirectReplace(ic, state, act.backspaces, text);
            mskey_free_action(act);
            if (keepHydrated) {
                state->hydratedWord = currentWord(state);
                state->hydratedLen = utf8CodepointLength(state->hydratedWord);
            }
            keyEvent.filterAndAccept();
            return;
        }
        mskey_free_action(act);
        if (state->hydratedLen > 0) {
            state->hydratedLen--;
            eraseLastCodepoints(state->hydratedWord, 1);
            expectEcho(state, state->hydratedWord);
        }
        return;
    }

    if (sym == FcitxKey_Tab || sym == FcitxKey_KP_Tab || sym == FcitxKey_Return || sym == FcitxKey_KP_Enter) {
        const uint32_t delim = (sym == FcitxKey_Tab || sym == FcitxKey_KP_Tab) ? '\t' : '\n';
        const bool vnEnabled = mskey_is_enabled(state->handle);
        const bool activeTyping = !state->holdEnglishActive
            && (vnEnabled || (settings_.macroEnabled && settings_.macroWhenEnglish));
        if (activeTyping) {
            supplyClipboard(state, delim);
            MsKeyAction act = mskey_process_key(state->handle, delim);
            if (act.kind == 1) {
                std::string text = act.text ? act.text : "";
                uint32_t bs = act.backspaces;
                mskey_free_action(act);
                const bool resend = !text.empty() && text.back() == static_cast<char>(delim);
                if (resend) {
                    text.pop_back();
                }
                if (!state->preedit.empty()) {
                    applyReplaceToUtf8(state->preedit, bs, text.c_str());
                    if (state->preedit.empty()) {
                        updateClientPreedit(ic, state);
                    }
                    flushPreedit(ic, state);
                } else {
                    commitDirectReplace(ic, state, state->hydratedLen > 0 ? std::min(bs, state->hydratedLen) : bs, text);
                }
                forgetHydratedWord(state);
                if (resend) {
                    ic->forwardKey(keyEvent.rawKey());
                    mskey_reset_word(state->handle);
                }
                forwardPendingCursorLeft(ic, state->handle);
                keyEvent.filterAndAccept();
                return;
            }
            mskey_free_action(act);
        }
        forgetHydratedWord(state);
        flushPreedit(ic, state);
        mskey_reset_word(state->handle);
        return;
    }

    if (isNavigationKeySym(sym)) {
        forgetHydratedWord(state);
        flushPreedit(ic, state);
        mskey_reset_word(state->handle);
        return;
    }

    uint32_t cp = keySymToCodepoint(sym);
    if (cp == 0) {
        forgetHydratedWord(state);
        flushPreedit(ic, state);
        mskey_reset_word(state->handle);
        return;
    }

    const bool vnEnabled = mskey_is_enabled(state->handle);
    const bool activeTyping = !state->holdEnglishActive
        && (vnEnabled || (settings_.macroEnabled && settings_.macroWhenEnglish));
    if (!activeTyping) {
        forgetHydratedWord(state);
        flushPreedit(ic, state);
        return;
    }

    const bool isDelim = mskey_is_active_delimiter(state->handle, cp);
    if (isDelim) {
        supplyClipboard(state, cp);
    } else if (usePreedit && state->preedit.empty() && state->hydratedLen == 0 && !currentWord(state).empty()) {
        mskey_reset_word(state->handle);
    }

    MsKeyAction act = mskey_process_key(state->handle, cp);
    uint32_t hydrated = state->hydratedLen;
    std::string hydratedWord = state->hydratedWord;
    forgetHydratedWord(state);

    if (isDelim) {
        if (act.kind == 1) {
            std::string text = act.text ? act.text : "";
            uint32_t bs = act.backspaces;
            mskey_free_action(act);
            if (usePreedit && !state->preedit.empty()) {
                applyReplaceToUtf8(state->preedit, bs, text.c_str());
                flushPreedit(ic, state);
            } else {
                uint32_t del = hydrated > 0 ? std::min(bs, hydrated) : bs;
                commitDirectReplace(ic, state, del, text);
            }
            forwardPendingCursorLeft(ic, state->handle);
            keyEvent.filterAndAccept();
            return;
        }
        mskey_free_action(act);
        if (usePreedit && !state->preedit.empty()) {
            appendUtf8(state->preedit, cp);
            flushPreedit(ic, state);
            keyEvent.filterAndAccept();
        }
        return;
    }

    if (usePreedit) {
        const bool replaced = act.kind == 1;
        const std::string text = replaced && act.text ? act.text : "";
        const uint32_t bs = act.backspaces;
        mskey_free_action(act);
        if (hydrated > 0) {
            expectEcho(state, currentWord(state));
            ic->deleteSurroundingText(-static_cast<int>(hydrated), hydrated);
            state->preedit = hydratedWord;
        }
        if (replaced) {
            composeWord(ic, state, bs, text);
            keyEvent.filterAndAccept();
            return;
        }
        if (state->preedit.empty() && currentWord(state).empty()) {
            return;
        }
        std::string typed;
        appendUtf8(typed, cp);
        composeWord(ic, state, 0, typed);
        keyEvent.filterAndAccept();
        return;
    }

    if (act.kind == 1) {
        std::string text = act.text ? act.text : "";
        uint32_t bs = act.backspaces;
        mskey_free_action(act);
        commitDirectReplace(ic, state, bs, text);
        forwardPendingCursorLeft(ic, state->handle);
        keyEvent.filterAndAccept();
        return;
    }
    mskey_free_action(act);
}

void MsKeyEngine::supplyClipboard(MsKeyState *state, uint32_t delimiter) {
    if (!mskey_needs_clipboard(state->handle, delimiter)) {
        return;
    }
    const std::string clip = readClipboardText();
    mskey_set_clipboard_text(state->handle, clip.empty() ? nullptr : clip.c_str());
}

fcitx::AddonInstance *MsKeyFactory::create(fcitx::AddonManager *manager) {
    return new MsKeyEngine(manager->instance());
}

}

using mskey::MsKeyFactory;
FCITX_ADDON_FACTORY(MsKeyFactory);
