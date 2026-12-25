#include "mskey_fcitx5.h"

#include <fcntl.h>
#include <sys/stat.h>
#include <unistd.h>

#include <chrono>
#include <cstdlib>
#include <filesystem>
#include <fstream>
#include <iostream>
#include <iterator>
#include <string>
#include <thread>
#include <tuple>
#include <vector>

#include <fcitx-utils/key.h>
#include <fcitx-utils/keysym.h>
#include <fcitx-utils/utf8.h>
#include <fcitx/inputcontextmanager.h>
#include <fcitx/inputmethodentry.h>
#include <fcitx/inputmethodgroup.h>
#include <fcitx/inputmethodmanager.h>
#include <fcitx/inputpanel.h>
#include <fcitx/surroundingtext.h>

namespace {

using fcitx::Key;
using fcitx::KeyState;
using fcitx::KeyStates;
using fcitx::KeySym;

enum class Updates { AtOnce, PerKey, OneKeyLate };

struct ClientKind {
    const char *name;
    bool preedit;
    bool surrounding;
    Updates updates;
    bool commitsOnUnfocus;
};

const ClientKind kComposing{"composing", true, true, Updates::AtOnce, false};
const ClientKind kComposingPerKey{"composing, one update per key", true, true, Updates::PerKey, false};
const ClientKind kComposingLate{"composing, late updates", true, true, Updates::OneKeyLate, false};
const ClientKind kComposingBlind{"composing, no surrounding text", true, false, Updates::AtOnce, false};
const ClientKind kComposingSelfCommit{"composing, commits on unfocus", true, true, Updates::AtOnce, true};
const ClientKind kPlain{"no preedit", false, true, Updates::AtOnce, false};
const ClientKind kPlainBlind{"no preedit, no surrounding text", false, false, Updates::AtOnce, false};

std::u32string toChars(const std::string &text) {
    std::u32string out;
    for (uint32_t ch : fcitx::utf8::MakeUTF8CharRange(text)) {
        out.push_back(ch);
    }
    return out;
}

std::string toUtf8(const std::u32string &chars) {
    std::string out;
    for (char32_t ch : chars) {
        out += fcitx::utf8::UCS4ToUTF8(ch);
    }
    return out;
}

class FakeClient : public fcitx::InputContext {
public:
    FakeClient(fcitx::InputContextManager &manager, const ClientKind &kind)
        : fcitx::InputContext(manager, "mskey-test"), kind_(kind) {
        created();
        fcitx::CapabilityFlags flags{fcitx::CapabilityFlag::FormattedPreedit};
        if (kind.preedit) {
            flags |= fcitx::CapabilityFlag::Preedit;
        }
        if (kind.surrounding) {
            flags |= fcitx::CapabilityFlag::SurroundingText;
        }
        if (kind.commitsOnUnfocus) {
            flags |= fcitx::CapabilityFlag::ClientUnfocusCommit;
        }
        setCapabilityFlags(flags);
    }

    ~FakeClient() override { destroy(); }

    const char *frontend() const override { return "mskey-test"; }

    void setDocument(const std::string &text, size_t selected) {
        doc_ = toChars(text);
        cursor_ = doc_.size();
        anchor_ = cursor_ - std::min(selected, cursor_);
        report();
    }

    void moveCaret(size_t position) {
        cursor_ = anchor_ = std::min(position, doc_.size());
        report();
    }

    void applyKey(const Key &key) {
        const KeySym sym = key.sym();
        if (key.states().testAny(KeyStates{KeyState::Ctrl, KeyState::Alt, KeyState::Super})) {
            log_ += "shortcut:" + Key::keySymToString(sym) + ";";
            return;
        }
        const bool shift = key.states().test(KeyState::Shift);
        if (sym == FcitxKey_BackSpace) {
            if (cursor_ != anchor_) {
                eraseSelection();
            } else if (cursor_ > 0) {
                doc_.erase(--cursor_, 1);
                anchor_ = cursor_;
            }
        } else if (sym == FcitxKey_Return || sym == FcitxKey_KP_Enter) {
            log_ += shift ? "shift+enter;" : "enter;";
            insert("\n");
        } else if (sym == FcitxKey_Tab || sym == FcitxKey_ISO_Left_Tab) {
            log_ += shift ? "shift+tab;" : "tab;";
            insert("\t");
        } else if (sym == FcitxKey_Escape) {
            log_ += "escape;";
        } else if (sym == FcitxKey_Left) {
            cursor_ = anchor_ = cursor_ > 0 ? cursor_ - 1 : 0;
        } else if (sym == FcitxKey_Home) {
            cursor_ = anchor_ = 0;
        } else {
            const std::string text = Key::keySymToUTF8(sym);
            if (text.empty()) {
                return;
            }
            insert(text);
        }
        changed();
    }

    void commitOwnPreedit() {
        const std::string text = inputPanel().clientPreedit().toStringForCommit();
        if (!text.empty()) {
            commits_++;
            insert(text);
            report();
        }
    }

    std::vector<std::tuple<std::string, size_t, size_t>> takeLateUpdates() { return std::move(late_); }

    void deliver(const std::vector<std::tuple<std::string, size_t, size_t>> &updates) {
        for (const auto &[text, cursor, anchor] : updates) {
            surroundingText().setText(text, cursor, anchor);
            updateSurroundingText();
        }
    }

    void keyDone() {
        if (dirty_) {
            dirty_ = false;
            report();
        }
    }

    std::string preedit() {
        return inputPanel().clientPreedit().toString() + inputPanel().preedit().toString();
    }

    std::string view() {
        const std::string composing = preedit();
        std::string out = toUtf8(doc_.substr(0, cursor_));
        if (!composing.empty()) {
            out += "{" + composing + "}";
        }
        out += toUtf8(doc_.substr(cursor_));
        return log_.empty() ? out : out + "|" + log_;
    }

    int commits() const { return commits_; }
    void note(const std::string &text) { log_ += text; }

protected:
    void commitStringImpl(const std::string &text) override {
        commits_++;
        insert(text);
        changed();
    }

    void deleteSurroundingTextImpl(int offset, unsigned int size) override {
        const long start = static_cast<long>(cursor_) + offset;
        if (!kind_.surrounding || start < 0 || static_cast<size_t>(start) + size > doc_.size()) {
            log_ += "bad-delete;";
            return;
        }
        doc_.erase(static_cast<size_t>(start), size);
        cursor_ = anchor_ = static_cast<size_t>(start);
        changed();
    }

    void forwardKeyImpl(const fcitx::ForwardKeyEvent &event) override {
        if (!event.isRelease()) {
            applyKey(event.rawKey());
        }
    }

    void updatePreeditImpl() override {}

private:
    void eraseSelection() {
        const size_t from = std::min(cursor_, anchor_);
        doc_.erase(from, std::max(cursor_, anchor_) - from);
        cursor_ = anchor_ = from;
    }

    void insert(const std::string &text) {
        eraseSelection();
        const std::u32string chars = toChars(text);
        doc_.insert(cursor_, chars);
        cursor_ += chars.size();
        anchor_ = cursor_;
    }

    void report() {
        if (kind_.surrounding) {
            surroundingText().setText(toUtf8(doc_), cursor_, anchor_);
            updateSurroundingText();
        }
    }

    void changed() {
        if (!kind_.surrounding) {
            return;
        }
        if (kind_.updates == Updates::AtOnce) {
            report();
        } else if (kind_.updates == Updates::PerKey) {
            dirty_ = true;
        } else {
            late_.emplace_back(toUtf8(doc_), cursor_, anchor_);
        }
    }

    ClientKind kind_;
    std::u32string doc_;
    size_t cursor_ = 0;
    size_t anchor_ = 0;
    std::string log_;
    int commits_ = 0;
    bool dirty_ = false;
    std::vector<std::tuple<std::string, size_t, size_t>> late_;
};

class Bench {
public:
    Bench(fcitx::Instance &instance, std::string root)
        : instance_(instance),
          root_(std::move(root)),
          entry_("mskey", "MS Key", "vi", "mskey") {
        std::filesystem::create_directories(root_ + "/config/mskey");
        std::filesystem::create_directories(root_ + "/bin");
        writeConfig("");
        engine_ = std::make_unique<mskey::MsKeyEngine>(&instance_);
    }

    std::string configPath() const { return root_ + "/config/mskey/config.json"; }
    std::string toolPath(const std::string &name) const { return root_ + "/bin/" + name; }

    void writeRaw(const std::string &path, const std::string &body, long ageSeconds) {
        {
            std::ofstream out(path, std::ios::trunc | std::ios::binary);
            out << body;
        }
        struct timespec times[2] = {{time(nullptr) - ageSeconds, ++tick_}, {time(nullptr) - ageSeconds, tick_}};
        utimensat(AT_FDCWD, path.c_str(), times, 0);
    }

    void writeConfig(const std::string &fields) {
        std::string body = R"({"config_version":1,"disable_on_non_us_layout":true)";
        if (!fields.empty()) {
            body += "," + fields;
        }
        writeRaw(configPath(), body + "}", 0);
    }

    void writeTool(const std::string &name, const std::string &script) {
        const std::string path = toolPath(name);
        {
            std::ofstream out(path, std::ios::trunc);
            out << "#!/bin/sh\n" << script << "\n";
        }
        chmod(path.c_str(), 0755);
    }

    std::string readFile(const std::string &path) const {
        std::ifstream in(path, std::ios::binary);
        return std::string(std::istreambuf_iterator<char>(in), std::istreambuf_iterator<char>());
    }

    FakeClient open(const ClientKind &kind) = delete;

    void focus(FakeClient &client) {
        fcitx::FocusInEvent event(&client);
        engine_->activate(entry_, event);
    }

    bool key(FakeClient &client, const Key &raw, bool release = false) {
        const auto late = client.takeLateUpdates();
        fcitx::KeyEvent event(&client, raw, release);
        engine_->keyEvent(entry_, event);
        if (!event.accepted() && !release) {
            client.applyKey(raw);
        }
        client.keyDone();
        client.deliver(late);
        return event.accepted();
    }

    bool tap(FakeClient &client, const Key &raw) {
        const bool taken = key(client, raw);
        key(client, raw, true);
        return taken;
    }

    void tapCtrlShift(FakeClient &client) {
        key(client, Key(FcitxKey_Control_L));
        key(client, Key(FcitxKey_Shift_L, KeyState::Ctrl));
        key(client, Key(FcitxKey_Shift_L, KeyStates{KeyState::Ctrl, KeyState::Shift}), true);
        key(client, Key(FcitxKey_Control_L, KeyState::Ctrl), true);
    }

    std::string mode(FakeClient &client) { return engine_->subMode(entry_, client); }

    void wantVietnamese(FakeClient &client, bool vietnamese) {
        if ((mode(client) == "V") != vietnamese) {
            tapCtrlShift(client);
        }
    }

    void play(FakeClient &client, const std::string &script) {
        const KeyStates ctrlShift{KeyState::Ctrl, KeyState::Shift};
        for (size_t i = 0; i < script.size();) {
            if (script[i] != '<') {
                const unsigned char ch = static_cast<unsigned char>(script[i++]);
                const bool upper = ch >= 'A' && ch <= 'Z';
                tap(client, Key(static_cast<KeySym>(ch), upper ? KeyStates{KeyState::Shift} : KeyStates{}));
                continue;
            }
            const size_t end = script.find('>', i);
            const std::string word = script.substr(i + 1, end - i - 1);
            i = end + 1;
            if (word == "bs") {
                tap(client, Key(FcitxKey_BackSpace));
            } else if (word == "esc") {
                tap(client, Key(FcitxKey_Escape));
            } else if (word == "enter") {
                tap(client, Key(FcitxKey_Return));
            } else if (word == "shift+enter") {
                tap(client, Key(FcitxKey_Return, KeyState::Shift));
            } else if (word == "tab") {
                tap(client, Key(FcitxKey_Tab));
            } else if (word == "shift+tab") {
                tap(client, Key(FcitxKey_ISO_Left_Tab, KeyState::Shift));
            } else if (word == "left") {
                tap(client, Key(FcitxKey_Left));
            } else if (word == "caps") {
                tap(client, Key(FcitxKey_Caps_Lock));
            } else if (word == "num") {
                tap(client, Key(FcitxKey_Num_Lock));
            } else if (word == "ctrl+shift") {
                tapCtrlShift(client);
            } else if (word == "undo") {
                key(client, Key(FcitxKey_Control_L));
                key(client, Key(FcitxKey_Shift_L, KeyState::Ctrl));
                const bool taken = key(client, Key(FcitxKey_Z, ctrlShift));
                key(client, Key(FcitxKey_Z, ctrlShift), true);
                key(client, Key(FcitxKey_Shift_L, ctrlShift), true);
                key(client, Key(FcitxKey_Control_L, KeyState::Ctrl), true);
                client.note(taken ? "undo-taken;" : "undo-left-to-app;");
            } else if (word == "undo, shift up first") {
                key(client, Key(FcitxKey_Control_L));
                key(client, Key(FcitxKey_Shift_L, KeyState::Ctrl));
                key(client, Key(FcitxKey_Z, ctrlShift));
                key(client, Key(FcitxKey_Shift_L, ctrlShift), true);
                key(client, Key(FcitxKey_z, KeyState::Ctrl), true);
                key(client, Key(FcitxKey_Control_L, KeyState::Ctrl), true);
            } else if (word == "reset") {
                fcitx::ResetEvent event(&client);
                engine_->reset(entry_, event);
            } else if (word == "click start") {
                client.commitOwnPreedit();
                fcitx::ResetEvent event(&client);
                engine_->reset(entry_, event);
                client.moveCaret(0);
            } else if (word == "focus out") {
                const int before = client.commits();
                const std::string composing = client.inputPanel().clientPreedit().toStringForCommit();
                if (client.capabilityFlags().test(fcitx::CapabilityFlag::ClientUnfocusCommit)) {
                    client.commitOwnPreedit();
                } else if (!composing.empty()) {
                    client.commitString(composing);
                }
                fcitx::FocusOutEvent event(&client);
                engine_->deactivate(entry_, event);
                client.note("commits=" + std::to_string(client.commits() - before) + ";");
            } else if (word == "switch input method") {
                const int before = client.commits();
                fcitx::InputContextSwitchInputMethodEvent event(
                    fcitx::InputMethodSwitchedReason::Other, "mskey", &client);
                engine_->deactivate(entry_, event);
                client.note("commits=" + std::to_string(client.commits() - before) + ";");
            } else if (word == "wait") {
                std::this_thread::sleep_for(std::chrono::milliseconds(700));
            } else {
                client.note("unknown-step:" + word + ";");
            }
        }
    }

    std::string run(
        const ClientKind &kind,
        const std::string &fields,
        const std::string &document,
        size_t selected,
        const std::string &script
    ) {
        writeConfig(fields);
        FakeClient client(instance_.inputContextManager(), kind);
        focus(client);
        wantVietnamese(client, fields.find("\"vietnamese_enabled\":false") == std::string::npos);
        if (!document.empty()) {
            client.setDocument(document, selected);
        }
        play(client, script);
        return client.view();
    }

    void expect(const std::string &name, const std::string &got, const std::string &want) {
        checks_++;
        if (got != want) {
            failures_++;
            std::cout << "FAIL " << name << "\n  got:  '" << got << "'\n  want: '" << want << "'" << std::endl;
        }
    }

    void typing(
        const std::string &name,
        const std::vector<ClientKind> &kinds,
        const std::string &fields,
        const std::string &document,
        const std::string &script,
        const std::string &want,
        size_t selected = 0
    ) {
        for (const ClientKind &kind : kinds) {
            expect(name + " [" + kind.name + "]", run(kind, fields, document, selected, script), want);
        }
    }

    fcitx::Instance &instance() { return instance_; }
    int failures() const { return failures_; }
    int checks() const { return checks_; }

private:
    fcitx::Instance &instance_;
    std::string root_;
    fcitx::InputMethodEntry entry_;
    std::unique_ptr<mskey::MsKeyEngine> engine_;
    long tick_ = 0;
    int checks_ = 0;
    int failures_ = 0;
};

void wholeWordStaysInOnePlace(Bench &bench) {
    const std::vector<ClientKind> composing{kComposing, kComposingPerKey, kComposingLate, kComposingBlind};
    const std::vector<ClientKind> all{kComposing, kComposingPerKey, kComposingLate, kComposingBlind, kPlain, kPlainBlind};
    bench.typing("w starts a word", all, "", "", "wngs ", "ứng ");
    bench.typing("w starts a word, horn pair", all, "", "", "wots ", "ướt ");
    bench.typing("two horn keys", all, "", "", "wowcs ", "ước ");
    bench.typing("ordinary sentence", all, "", "", "tieesng vieejt ", "tiếng việt ");
    bench.typing("capital after a full stop", all, R"("auto_capitalize_sentence":true)", "", "xong. anhs ", "xong. Ánh ");
    bench.typing("word still being composed", composing, "", "", "tooi ddi hocj", "tôi đi {học}");
    bench.typing("backspace inside the word", all, "", "", "chaof<bs><bs>eef ", "chề ");
    bench.typing("caps lock keeps the word", all, "", "", "ti<caps>eesng ", "tiếng ");
    bench.typing("num lock keeps the word", all, "", "", "ti<num>eesng ", "tiếng ");
    bench.typing("literal bracket ends the word", all, "", "", "chuwx]] ", "chữ] ");
    bench.typing("viqr escape", all, R"("input_method":"Viqr")", "", "ddi\\. ", "đi. ");
    bench.typing("code-like text is left alone", all, "", "", "http://tieesng a@b.c ", "http://tieesng a@b.c ");
    bench.typing("composite charset", {kComposing, kComposingBlind, kPlainBlind}, R"("charset":"UnicodeComposite")", "", "chaof<bs>s ", "cha\xCC\x81 ");
}

void existingWordIsReedited(Bench &bench) {
    const std::vector<ClientKind> seeing{kComposing, kComposingPerKey, kComposingLate, kPlain};
    bench.typing("tone then letters on an existing word", seeing, "", "ca", "snhf ", "cành ");
    bench.typing("tone change on an existing word", seeing, "", "hoa", "fngs ", "hoáng ");
    bench.typing("vowel mark on an existing word", seeing, "", "tien", "egs ", "tiếng ");
    bench.typing("plain letters on an existing word", seeing, "", "ti", "nh ", "tinh ");
    bench.typing("word after a non-breaking space", seeing, "", "xin\u00a0", "chaof ", "xin\u00a0chào ");
    bench.typing("backspace into the previous word", {kComposing, kComposingPerKey, kComposingLate}, "", "", "chaof <bs>s ", "cháo ");
    bench.typing("old-style tone moves back after backspace", {kComposing}, R"("modern_tone":false)", "hoàn", "<bs>j ", "họa ");
    bench.typing("existing word moves into the preedit", {kComposing}, "", "chao", "f", "{chào}");
    bench.typing("caret moved to another word", {kComposing, kPlain}, "", "hoc", "<wait>j ", "học ");
    bench.typing("caret moved inside the word", {kComposing, kComposingPerKey, kComposingLate, kPlain}, "", "", "tieesng<left>s ", "tiêns g");
    bench.typing("backspace over a literal bracket reopens a visible word", seeing, "", "", "chuwx]]<bs>s ", "chứ ");
    bench.typing("backspace over a literal bracket leaves an unseen word", {kComposingBlind}, "", "", "chuwx]]<bs>s ", "chữs ");
    bench.typing(
        "an erased full stop starts no sentence",
        {kComposing, kComposingPerKey, kComposingLate, kComposingBlind},
        R"("auto_capitalize_sentence":true)",
        "",
        "xong.<bs> anhs ",
        "xong ánh ");
    bench.typing("no surrounding text means no re-edit", {kComposingBlind, kPlainBlind}, "", "ca", "snhf ", "casnhf ");
}

void selectionIsReplaced(Bench &bench) {
    const std::vector<ClientKind> seeing{kComposing, kComposingPerKey, kComposingLate, kPlain};
    bench.typing("letter over a selection", seeing, "", "xin chao", "b ", "xin b ", 4);
    bench.typing("tone key over a selection", seeing, "", "xin chao", "f ", "xin f ", 4);
    bench.typing("word over a selection", seeing, "", "xin chao", "aa ", "xin â ", 4);
    bench.typing("backspace then word over a selection", seeing, "", "xin chao", "<bs>as ", "xin á ", 4);
}

void compositionEndsOnce(Bench &bench) {
    bench.typing("client reset drops the preedit", {kComposing, kComposingBlind}, "", "", "chaof<reset>", "");
    bench.typing("focus out, framework commits", {kComposing, kComposingBlind}, "", "", "chaof<focus out>", "chào|commits=1;");
    bench.typing("focus out, client commits", {kComposingSelfCommit}, "", "", "chaof<focus out>", "chào|commits=1;");
    bench.typing("focus out with a re-edited word", {kComposing, kComposingSelfCommit}, "", "ti", "n<focus out>", "tin|commits=1;");
    bench.typing("switching input method commits", {kComposing, kComposingBlind}, "", "", "chaof<switch input method>", "chào|commits=1;");
    bench.typing("click elsewhere then type", {kComposing}, "", "", "chaof<click start>x ", "x chào");
    bench.typing("focus out without preedit", {kPlain, kPlainBlind}, "", "", "chaof<focus out>", "chào|commits=0;");
}

void enterAndTabStayKeys(Bench &bench) {
    const std::vector<ClientKind> all{kComposing, kComposingPerKey, kComposingLate, kComposingBlind, kPlain, kPlainBlind};
    bench.typing("enter after a rewritten word", all, "", "", "text<enter>", "text\n|enter;");
    bench.typing("shift+enter after a rewritten word", all, "", "", "text<shift+enter>", "text\n|shift+enter;");
    bench.typing("tab after a rewritten word", all, "", "", "text<tab>", "text\t|tab;");
    bench.typing("shift+tab after a rewritten word", all, "", "", "text<shift+tab>", "text\t|shift+tab;");
    bench.typing("enter after a vietnamese word", all, "", "", "chaof<enter>", "chào\n|enter;");
    bench.typing("typing goes on after enter", all, "", "", "user<enter>chaof ", "user\nchào |enter;");
    bench.typing(
        "macro on space, enter and tab",
        all,
        R"("macros":[{"shortcut":"brb","expansion":"be right back","enabled":true}])",
        "",
        "brb brb<enter>brb<tab>",
        "be right back be right back\nbe right back\t|enter;tab;");
}

void escapeEndsTheWord(Bench &bench) {
    const std::vector<ClientKind> all{kComposing, kComposingPerKey, kComposingLate, kComposingBlind, kPlain, kPlainBlind};
    bench.typing("escape restores the typed keys", all, "", "", "vieejt<esc>", "vieejt");
    bench.typing("next word after escape", all, "", "", "vieejt<esc> chaof ", "vieejt chào ");
    bench.typing("second escape goes to the app", all, "", "", "nhuw<esc><esc>x ", "nhuwx |escape;");
    bench.typing("escape with nothing typed goes to the app", all, "", "", "<esc>abc ", "abc |escape;");
    bench.typing("escape after a finished word goes to the app", all, "", "", "vieejt <esc>", "việt |escape;");
    bench.typing(
        "typing straight after escape",
        {kComposing, kComposingPerKey, kComposingLate, kPlain, kPlainBlind},
        "",
        "",
        "vieejt<esc>as ",
        "vieejtas ");
}

void undoHotkey(Bench &bench) {
    const std::vector<ClientKind> all{kComposing, kComposingPerKey, kComposingLate, kComposingBlind, kPlain, kPlainBlind};
    bench.typing("undo while composing", all, "", "", "chaof<undo> ", "chaof |shortcut:Shift_L;undo-taken;");
    bench.typing("undo after the space", all, "", "", "chaof <undo>", "chaof |shortcut:Shift_L;undo-taken;");
    bench.typing("undo twice returns the word", all, "", "", "chaof<undo><undo> ", "chào |shortcut:Shift_L;undo-taken;shortcut:Shift_L;undo-taken;");
    bench.typing("nothing to undo leaves the key to the app", all, "", "", "<undo>", "|shortcut:Shift_L;shortcut:Z;undo-left-to-app;");
    bench.typing("no undo across enter", all, "", "", "chaof<enter><undo>", "chào\n|enter;shortcut:Shift_L;shortcut:Z;undo-left-to-app;");
    for (const char *script : {"chaof<undo> xin ", "chaof<undo, shift up first> xin "}) {
        FakeClient client(bench.instance().inputContextManager(), kComposing);
        bench.writeConfig("");
        bench.focus(client);
        bench.wantVietnamese(client, true);
        bench.play(client, script);
        bench.expect(std::string("undo does not switch the input mode: ") + script, bench.mode(client), "V");
    }
    {
        FakeClient client(bench.instance().inputContextManager(), kComposing);
        bench.writeConfig("");
        bench.focus(client);
        bench.wantVietnamese(client, true);
        bench.play(client, "chaof");
        const KeyStates ctrlShift{KeyState::Ctrl, KeyState::Shift};
        bench.key(client, Key(FcitxKey_Z, ctrlShift));
        bench.key(client, Key(FcitxKey_Z, ctrlShift));
        bench.key(client, Key(FcitxKey_Z, ctrlShift));
        bench.expect("a held undo key acts once", client.preedit(), "chaof");
    }
}

void hotkeysOnNamedKeys(Bench &bench) {
    struct Case {
        const char *name;
        uint32_t keyCode;
        KeySym sym;
        bool fires;
    };
    const Case cases[] = {
        {"Delete", 0x2E, FcitxKey_Delete, true},
        {"Delete on the keypad", 0x2E, FcitxKey_KP_Delete, true},
        {"Delete is not the full stop", 0x2E, FcitxKey_period, false},
        {"Down is not an opening bracket", 0x28, FcitxKey_parenleft, false},
        {"Home on the keypad", 0x24, FcitxKey_KP_Home, true},
        {"Menu", 0x5D, FcitxKey_Menu, true},
        {"keypad 1", 0x61, FcitxKey_KP_1, true},
        {"keypad 1 is not a", 0x61, FcitxKey_a, false},
        {"keypad plus", 0x6B, FcitxKey_KP_Add, true},
        {"keypad plus is not k", 0x6B, FcitxKey_k, false},
        {"F13", 0x7C, FcitxKey_F13, true},
        {"F24", 0x87, FcitxKey_F24, true},
        {"e acute", 0xE9, FcitxKey_eacute, true},
        {"right guillemet", 0x010000BB, FcitxKey_guillemotright, true},
        {"equals is not a guillemet", 0xBB, FcitxKey_guillemotright, false},
        {"equals", 0xBB, FcitxKey_equal, true},
        {"raw key saved by 0.2.24", FcitxKey_Delete, FcitxKey_Delete, true},
        {"unset", 0, FcitxKey_VoidSymbol, false},
    };
    for (const Case &item : cases) {
        for (const bool alt : {false, true}) {
            FakeClient client(bench.instance().inputContextManager(), kComposing);
            bench.writeConfig(
                R"("switch_preset":"Custom","custom_switch_hotkey":{"ctrl":true,"alt":)" + std::string(alt ? "true" : "false")
                + R"(,"shift":false,"win_cmd":false,"key_code":)" + std::to_string(item.keyCode) + "}");
            bench.focus(client);
            const std::string before = bench.mode(client);
            const KeyStates states = alt ? KeyStates{KeyState::Ctrl, KeyState::Alt} : KeyStates{KeyState::Ctrl};
            bench.tap(client, Key(item.sym, states));
            const bool fired = bench.mode(client) != before;
            bench.expect(
                std::string("hotkey on ") + item.name + (alt ? " with alt" : ""),
                fired ? "fires" : "stays",
                item.fires ? "fires" : "stays");
        }
    }
}

void switchingModes(Bench &bench) {
    const std::string switchOnDigit =
        R"("switch_preset":"Custom","custom_switch_hotkey":{"ctrl":true,"alt":false,"shift":true,"win_cmd":false,"key_code":49})";
    const std::string switchOnSemicolon =
        R"("switch_preset":"Custom","custom_switch_hotkey":{"ctrl":true,"alt":false,"shift":true,"win_cmd":false,"key_code":186})";
    const KeyStates ctrlShift{KeyState::Ctrl, KeyState::Shift};
    {
        FakeClient first(bench.instance().inputContextManager(), kComposing);
        FakeClient second(bench.instance().inputContextManager(), kComposing);
        bench.writeConfig("");
        bench.focus(first);
        bench.wantVietnamese(first, true);
        bench.play(first, "chaof<ctrl+shift>");
        bench.expect("switching commits the word", first.view(), "chào|shortcut:Shift_L;");
        bench.focus(second);
        bench.play(second, "chaof ");
        bench.expect("the mode is shared by every window", second.view() + "|" + bench.mode(second), "chaof |E");
        const bool saved = bench.readFile(bench.configPath()).find("\"vietnamese_enabled\": false") != std::string::npos;
        bench.expect("the mode is saved", saved ? "saved" : "not saved", "saved");
        bench.play(second, "<ctrl+shift>chaof ");
        bench.expect("switching back", second.view() + "|" + bench.mode(second), "chaof chào |shortcut:Shift_L;|V");
    }
    {
        FakeClient client(bench.instance().inputContextManager(), kComposing);
        bench.writeConfig(switchOnDigit);
        bench.focus(client);
        bench.wantVietnamese(client, true);
        const Key shiftedOne(FcitxKey_exclam, ctrlShift, 10);
        const bool taken = bench.key(client, shiftedOne);
        bench.key(client, shiftedOne);
        bench.key(client, shiftedOne);
        const std::string held = bench.mode(client);
        bench.key(client, Key(FcitxKey_1, KeyStates{}, 10), true);
        bench.key(client, shiftedOne);
        bench.expect("ctrl+shift+1 switches once while held, again when pressed again", held + bench.mode(client) + (taken ? "+" : "-"), "EV+");
        bench.key(client, Key(FcitxKey_1, KeyStates{}, 10), true);
    }
    {
        FakeClient client(bench.instance().inputContextManager(), kComposing);
        bench.writeConfig(switchOnSemicolon);
        bench.focus(client);
        bench.wantVietnamese(client, true);
        const Key shiftedSemicolon(FcitxKey_colon, ctrlShift, 47);
        bench.key(client, shiftedSemicolon);
        bench.expect("ctrl+shift+; switches", bench.mode(client), "E");
        bench.key(client, shiftedSemicolon, true);
        bench.key(client, shiftedSemicolon);
        bench.key(client, shiftedSemicolon, true);
    }
    {
        FakeClient client(bench.instance().inputContextManager(), kComposing);
        bench.writeConfig("");
        bench.focus(client);
        bench.wantVietnamese(client, true);
        bench.key(client, Key(FcitxKey_Control_L));
        bench.key(client, Key(FcitxKey_Shift_L, KeyState::Ctrl));
        std::this_thread::sleep_for(std::chrono::milliseconds(700));
        bench.key(client, Key(FcitxKey_Shift_L, ctrlShift), true);
        bench.key(client, Key(FcitxKey_Control_L, KeyState::Ctrl), true);
        bench.expect("ctrl+shift held for long does not switch", bench.mode(client), "V");
        const KeyStates withAlt{KeyState::Ctrl, KeyState::Shift, KeyState::Alt};
        bench.key(client, Key(FcitxKey_Control_L));
        bench.key(client, Key(FcitxKey_Shift_L, KeyState::Ctrl));
        bench.key(client, Key(FcitxKey_Alt_L, ctrlShift));
        bench.key(client, Key(FcitxKey_Alt_L, withAlt), true);
        bench.key(client, Key(FcitxKey_Shift_L, ctrlShift), true);
        bench.key(client, Key(FcitxKey_Control_L, KeyState::Ctrl), true);
        bench.expect("ctrl+shift+alt does not switch", bench.mode(client), "V");
        const KeyStates withSuper{KeyState::Ctrl, KeyState::Super};
        bench.key(client, Key(FcitxKey_Super_L));
        bench.key(client, Key(FcitxKey_Control_L, KeyState::Super));
        bench.key(client, Key(FcitxKey_Shift_L, withSuper));
        bench.key(client, Key(FcitxKey_Shift_L, KeyStates{KeyState::Ctrl, KeyState::Super, KeyState::Shift}), true);
        bench.key(client, Key(FcitxKey_Control_L, withSuper), true);
        bench.key(client, Key(FcitxKey_Super_L, KeyState::Super), true);
        bench.expect("super+ctrl+shift does not switch", bench.mode(client), "V");
        bench.tapCtrlShift(client);
        bench.expect("a short ctrl+shift still switches afterwards", bench.mode(client), "E");
        bench.tapCtrlShift(client);
        bench.expect("and switches back", bench.mode(client), "V");
    }
    {
        FakeClient client(bench.instance().inputContextManager(), kComposing);
        bench.writeConfig(R"("switch_preset":"CtrlSpace")");
        bench.focus(client);
        const std::string start = bench.mode(client);
        const Key ctrlSpace(FcitxKey_space, KeyState::Ctrl, 65);
        bench.key(client, Key(FcitxKey_Control_L));
        bench.key(client, ctrlSpace);
        bench.key(client, ctrlSpace);
        const std::string held = bench.mode(client);
        bench.key(client, Key(FcitxKey_Control_L));
        bench.key(client, ctrlSpace);
        bench.expect("a second press without release events switches back", held == start ? "stuck" : bench.mode(client), start);
        bench.key(client, ctrlSpace, true);
    }
    {
        FakeClient client(bench.instance().inputContextManager(), kComposing);
        bench.writeConfig("");
        bench.focus(client);
        bench.wantVietnamese(client, true);
        std::this_thread::sleep_for(std::chrono::milliseconds(300));
        bench.key(client, Key(FcitxKey_Num_Lock));
        const std::string before = bench.readFile(bench.configPath());
        bench.tapCtrlShift(client);
        const std::string switched = bench.mode(client);
        bench.writeRaw(bench.configPath(), before, 0);
        FakeClient next(bench.instance().inputContextManager(), kComposing);
        bench.focus(next);
        bench.expect("the previous settings written back restore the mode", switched + bench.mode(next), "EV");
    }
    bench.typing("english mode leaves keys alone", {kComposing, kPlain}, R"("vietnamese_enabled":false)", "", "chaof <bs>s<enter>", "chaofs\n|enter;");
    bench.typing(
        "macros in english mode",
        {kComposing, kPlain},
        R"("vietnamese_enabled":false,"macro_when_english":true,"macros":[{"shortcut":"brb","expansion":"be right back","enabled":true}])",
        "",
        "brb chaof ",
        "be right back chaof ");
    bench.typing("caps lock quick switch", {kComposing}, R"("quick_capslock_switch":true)", "", "chaof <caps>chaof <caps>", "chào chaof ");
}

void configurationFiles(Bench &bench) {
    bench.writeRaw(bench.configPath(), "\xEF\xBB\xBF{\"input_method\":\"Vni\",\"theme\":\"Neon\"}", 0);
    {
        FakeClient client(bench.instance().inputContextManager(), kComposing);
        bench.focus(client);
        bench.wantVietnamese(client, true);
        bench.play(client, "tie6ng1 ");
        bench.expect("a byte order mark and an unknown value keep the rest", client.view(), "tiếng ");
    }
    const std::string shared = bench.toolPath("shared.json");
    bench.writeRaw(shared, "{\"input_method\":", -5);
    bench.writeConfig(R"("input_method":"Vni","sync_config_path":")" + shared + "\"");
    {
        FakeClient client(bench.instance().inputContextManager(), kComposing);
        bench.focus(client);
        bench.wantVietnamese(client, true);
        bench.play(client, "tie6ng1 ");
        bench.expect("a broken shared file falls back to the local one", client.view(), "tiếng ");
    }
    bench.writeRaw(shared, R"({"input_method":"Telex"})", -5);
    bench.writeConfig(R"("input_method":"Vni","sync_config_path":")" + shared + "\"");
    {
        FakeClient client(bench.instance().inputContextManager(), kComposing);
        bench.focus(client);
        bench.wantVietnamese(client, true);
        bench.play(client, "tieesng ");
        bench.expect("a newer shared file is used", client.view(), "tiếng ");
    }
    bench.writeRaw(shared, R"({"input_method":"Vni"})", 60);
    bench.writeConfig(R"("input_method":"Telex","modern_tone":false,"sync_config_path":")" + shared + "\"");
    {
        FakeClient client(bench.instance().inputContextManager(), kComposing);
        bench.focus(client);
        bench.wantVietnamese(client, true);
        bench.play(client, "hoa2 ");
        bench.expect("an older shared file is merged with a newer local one", client.view(), "hòa ");
        const std::string saved = bench.readFile(bench.configPath());
        bench.expect("the merge is saved", saved.find("\"input_method\": \"Vni\"") != std::string::npos ? "saved" : saved, "saved");
        bench.play(client, "<ctrl+shift>");
        const std::string english = "\"vietnamese_enabled\": false";
        const bool stored = bench.readFile(bench.configPath()).find(english) != std::string::npos;
        bench.expect("a mode switch is saved on this machine", stored ? "saved" : "not saved", "saved");
        const bool sent = bench.readFile(shared).find(english) != std::string::npos;
        bench.expect("a mode switch stays out of the shared file", sent ? "sent" : "not sent", "not sent");
        bench.play(client, "<ctrl+shift>");
    }
    std::filesystem::remove(shared);
    std::filesystem::remove(bench.configPath().substr(0, bench.configPath().rfind('.')) + ".synced.json");
}

void unusableConfiguration(Bench &bench) {
    const std::string notice = bench.toolPath("notice");
    bench.writeTool("notify-send", "echo \"$*\" >> \"" + notice + "\"");
    const auto noticesAtStart = [&] {
        std::filesystem::remove(notice);
        mskey::MsKeyEngine engine(&bench.instance());
        for (int i = 0; i < 40 && bench.readFile(notice).empty(); i++) {
            std::this_thread::sleep_for(std::chrono::milliseconds(25));
        }
        const std::string text = bench.readFile(notice);
        if (text.empty()) {
            return std::string("silent");
        }
        return std::string(text.find(bench.configPath()) != std::string::npos ? "named" : text);
    };
    bench.writeConfig("");
    bench.expect("a good configuration starts silently", noticesAtStart(), "silent");
    bench.writeRaw(bench.configPath(), "", 0);
    bench.expect("an empty configuration starts silently", noticesAtStart(), "silent");
    const std::string damaged = "{\"input_method\":";
    bench.writeRaw(bench.configPath(), damaged, 0);
    bench.expect("a damaged configuration is reported", noticesAtStart(), "named");
    bench.expect("a damaged configuration is left alone", bench.readFile(bench.configPath()), damaged);
    std::filesystem::remove(bench.configPath());
    bench.expect("a missing configuration starts silently", noticesAtStart(), "silent");
    std::filesystem::create_directory(bench.configPath());
    bench.expect("an unreadable configuration is reported", noticesAtStart(), "named");
    std::filesystem::remove(bench.configPath());
    bench.writeConfig("");
}

void clipboardMacro(Bench &bench) {
    const std::string macro = R"("macros":[{"shortcut":"cb","expansion":"[{clipboard}]","enabled":true}])";
    const std::string marker = bench.toolPath("ran");
    const auto timed = [&](const std::string &script, long &elapsedMs) {
        std::filesystem::remove(marker);
        const auto start = std::chrono::steady_clock::now();
        const std::string out = bench.run(kComposing, macro, "", 0, script);
        elapsedMs = std::chrono::duration_cast<std::chrono::milliseconds>(
            std::chrono::steady_clock::now() - start).count();
        return out;
    };
    long elapsed = 0;
    bench.writeTool("xclip", "touch \"" + marker + "\"; printf 'Chào'");
    bench.expect("clipboard macro", timed("cb ", elapsed), "[Chào] ");
    bench.writeTool("xclip", "head -c 200000 /dev/zero | tr '\\0' a");
    bench.expect("200 kB clipboard", std::to_string(timed("cb ", elapsed).size()), "200003");
    bench.writeTool("xclip", "head -c 1048575 /dev/zero | tr '\\0' a; printf 'ếếếế'; sleep 5");
    bench.expect("clipboard over the limit is cut at a whole character", std::to_string(timed("cb ", elapsed).size()), "1048578");
    bench.writeTool("xclip", "sleep 5; printf x");
    bench.writeTool("xsel", "sleep 5; printf x");
    bench.expect("a hung clipboard tool gives an empty value", timed("cb ", elapsed), "[] ");
    bench.expect("a hung clipboard tool is stopped quickly", elapsed < 2000 ? "quick" : std::to_string(elapsed) + " ms", "quick");
    bench.writeTool("xclip", "touch \"" + marker + "\"; printf x");
    timed("xin chaof ", elapsed);
    bench.expect("ordinary words start no clipboard tool", std::filesystem::exists(marker) ? "started" : "idle", "idle");
}

void convertAndLayout(Bench &bench) {
    const std::string calls = bench.toolPath("converter-calls");
    bench.writeTool("mskey-linux", "echo \"$1\" >> \"" + calls + "\"");
    const auto converterCalls = [&] {
        std::this_thread::sleep_for(std::chrono::milliseconds(400));
        std::string out = bench.readFile(calls);
        for (char &ch : out) {
            if (ch == '\n') {
                ch = ';';
            }
        }
        return out;
    };
    const KeyStates ctrlShift{KeyState::Ctrl, KeyState::Shift};
    {
        FakeClient client(bench.instance().inputContextManager(), kComposing);
        bench.writeConfig("");
        bench.focus(client);
        bench.wantVietnamese(client, true);
        const bool taken = bench.tap(client, Key(FcitxKey_F6, ctrlShift));
        bench.expect("clipboard convert hotkey opens the converter", converterCalls() + (taken ? "+" : "-"), "--convert;+");
        client.setDocument("Tie^'ng Vie^.t", 14);
        bench.tap(client, Key(FcitxKey_F7, ctrlShift));
        bench.expect("selection convert hotkey rewrites the selection", client.view() + "|" + converterCalls(), "Tiếng Việt|--convert;");
        client.setDocument("", 0);
        bench.tap(client, Key(FcitxKey_F7, ctrlShift));
        bench.expect("selection convert without a selection opens the converter", converterCalls(), "--convert;--convert;");
    }
    auto group = bench.instance().inputMethodManager().currentGroup();
    group.setDefaultLayout("fr");
    bench.instance().inputMethodManager().setGroup(group);
    bench.typing("a non-US layout is left alone", {kComposing, kPlain}, "", "", "chaof ", "chaof ");
    bench.typing("unless the option is off", {kComposing}, R"("disable_on_non_us_layout":false)", "", "chaof ", "chào ");
    group.setDefaultLayout("us");
    bench.instance().inputMethodManager().setGroup(group);
    bench.typing("back on the US layout", {kComposing}, "", "", "chaof ", "chào ");
}

}

int main(int argc, char **argv) {
    char pattern[] = "/tmp/mskey-addon-test-XXXXXX";
    const char *made = mkdtemp(pattern);
    if (!made) {
        std::cout << "cannot create a temporary directory" << std::endl;
        return 2;
    }
    const std::string root = made;
    const char *oldPath = std::getenv("PATH");
    setenv("XDG_CONFIG_HOME", (root + "/config").c_str(), 1);
    setenv("HOME", root.c_str(), 1);
    setenv("PATH", (root + "/bin:" + (oldPath ? oldPath : "/usr/bin:/bin")).c_str(), 1);
    unsetenv("WAYLAND_DISPLAY");
    unsetenv("DISPLAY");

    int failures = 0;
    int checks = 0;
    {
        fcitx::Instance instance(argc, argv);
        instance.inputMethodManager().addEmptyGroup("Default");
        Bench bench(instance, root);
        wholeWordStaysInOnePlace(bench);
        existingWordIsReedited(bench);
        selectionIsReplaced(bench);
        compositionEndsOnce(bench);
        enterAndTabStayKeys(bench);
        escapeEndsTheWord(bench);
        undoHotkey(bench);
        hotkeysOnNamedKeys(bench);
        switchingModes(bench);
        configurationFiles(bench);
        unusableConfiguration(bench);
        clipboardMacro(bench);
        convertAndLayout(bench);
        failures = bench.failures();
        checks = bench.checks();
        std::cout << checks << " checks, " << failures << " failed" << std::endl;
        std::error_code ignored;
        std::filesystem::remove_all(root, ignored);
        std::cout.flush();
        _exit(failures == 0 ? 0 : 1);
    }
}
