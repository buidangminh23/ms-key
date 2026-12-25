#ifndef MSKEY_FCITX5_H
#define MSKEY_FCITX5_H

#include <chrono>
#include <cstdint>
#include <deque>
#include <memory>
#include <string>
#include <utility>

#include <fcitx-utils/handlertable.h>
#include <fcitx/addonfactory.h>
#include <fcitx/addonmanager.h>
#include <fcitx/event.h>
#include <fcitx/inputcontext.h>
#include <fcitx/inputcontextproperty.h>
#include <fcitx/inputmethodengine.h>
#include <fcitx/instance.h>

#include "mskey_core.h"

namespace mskey {

enum class HoldEnglishKeyMode {
    None,
    RightShift,
    LeftShift,
    RightAlt,
    RightCtrl,
    CapsLock,
};

enum class SwitchPresetMode {
    CtrlShift,
    AltZ,
    CtrlSpace,
    ShiftShift,
    Custom,
};

struct KeyCombo {
    bool ctrl = false;
    bool alt = false;
    bool shift = false;
    bool winCmd = false;
    uint32_t keyCode = 0;
};

struct ParsedSettings {
    bool vietnameseEnabled = true;
    bool usePreedit = true;
    bool macroEnabled = true;
    bool macroWhenEnglish = false;
    bool quickCapslockSwitch = false;
    bool reeditSurroundingWord = true;
    bool standardKeySend = false;
    bool disableOnNonUsLayout = true;
    bool beepOnSwitch = false;
    bool showSwitchOsd = false;
    bool showCaretOsd = false;
    HoldEnglishKeyMode holdEnglishKey = HoldEnglishKeyMode::None;
    SwitchPresetMode switchPreset = SwitchPresetMode::CtrlShift;
    KeyCombo customSwitchHotkey;
    KeyCombo undoLastWordHotkey;
    KeyCombo clipboardConvertHotkey;
    KeyCombo convertSelectionHotkey;
};

class MsKeyState : public fcitx::InputContextProperty {
public:
    MsKeyState();
    ~MsKeyState() override;

    MsKeyState(const MsKeyState &) = delete;
    MsKeyState &operator=(const MsKeyState &) = delete;

    MsKeyHandle *handle = nullptr;
    std::string preedit;
    std::string hydratedWord;
    uint32_t hydratedLen = 0;
    uint32_t suppressSurroundingCount = 0;
    std::chrono::steady_clock::time_point suppressUntil;
    std::string expectedTail;
    uint64_t configGeneration = 0;
    bool active = false;
    bool holdEnglishActive = false;
    bool ctrlShiftPrimed = false;
    bool ctrlShiftTainted = false;
    std::chrono::steady_clock::time_point ctrlShiftPrimedAt;
    bool shiftTainted = false;
    bool shiftHeldForTap = false;
    std::chrono::steady_clock::time_point shiftPressAt;
    std::chrono::steady_clock::time_point lastShiftTapAt;
    bool hasLastShiftTap = false;
    bool hasHeldHotkey = false;
    uint32_t heldHotkey = 0;
    std::chrono::steady_clock::time_point heldHotkeyAt;
    std::deque<std::pair<std::string, std::chrono::steady_clock::time_point>> recentWords;
    std::chrono::steady_clock::time_point lastTypingKeyAt;
    std::chrono::steady_clock::time_point backspaceEchoUntil;
    bool hasTypingKey = false;
    bool hasBackspaceEcho = false;
    bool surroundingPending = false;
};

class MsKeyEngine : public fcitx::InputMethodEngineV2 {
public:
    explicit MsKeyEngine(fcitx::Instance *instance);

    void activate(const fcitx::InputMethodEntry &entry, fcitx::InputContextEvent &event) override;
    void deactivate(const fcitx::InputMethodEntry &entry, fcitx::InputContextEvent &event) override;
    void reset(const fcitx::InputMethodEntry &entry, fcitx::InputContextEvent &event) override;
    void keyEvent(const fcitx::InputMethodEntry &entry, fcitx::KeyEvent &keyEvent) override;
    std::string subMode(const fcitx::InputMethodEntry &entry, fcitx::InputContext &inputContext) override;

private:
    void handleKeyEvent(const fcitx::InputMethodEntry &entry, fcitx::KeyEvent &keyEvent);
    void refreshConfig(bool force);
    void syncState(fcitx::InputContext *ic, MsKeyState *state);
    void toggleVietnamese(fcitx::InputContext *ic, MsKeyState *state);
    void convertSelection(fcitx::InputContext *ic, MsKeyState *state);
    void supplyClipboard(MsKeyState *state, uint32_t delimiter);
    bool isUsLayout(const fcitx::InputMethodEntry &entry) const;
    bool usesPreedit(fcitx::InputContext *ic) const;
    bool hasSelection(fcitx::InputContext *ic) const;
    bool echoesPending(MsKeyState *state);
    void expectEcho(MsKeyState *state, const std::string &tail);
    void forgetEchoes(MsKeyState *state);
    void forgetHydratedWord(MsKeyState *state);
    void clearComposition(fcitx::InputContext *ic, MsKeyState *state);
    bool isRepeatedHotkey(const fcitx::KeyEvent &keyEvent, MsKeyState *state);
    void holdHotkey(fcitx::KeyEvent &keyEvent, MsKeyState *state);
    void releaseHotkey(const fcitx::KeyEvent &keyEvent, MsKeyState *state);
    void hydrateFromSurrounding(fcitx::InputContext *ic, MsKeyState *state);
    void surroundingTextUpdated(fcitx::InputContext *ic, MsKeyState *state);
    bool surroundingWordDiffers(fcitx::InputContext *ic, MsKeyState *state, std::string &tail);
    std::string currentWord(MsKeyState *state);
    void forgetOldWords(MsKeyState *state);
    void caretLeftTypedWord(MsKeyState *state);
    void updateClientPreedit(fcitx::InputContext *ic, MsKeyState *state);
    void flushPreedit(fcitx::InputContext *ic, MsKeyState *state);
    void dropPreedit(fcitx::InputContext *ic, MsKeyState *state);
    void deleteBeforeCursor(fcitx::InputContext *ic, MsKeyState *state, uint32_t count);
    void composeWord(
        fcitx::InputContext *ic,
        MsKeyState *state,
        uint32_t backspaces,
        const std::string &text
    );
    void commitDirectReplace(
        fcitx::InputContext *ic,
        MsKeyState *state,
        uint32_t backspaces,
        const std::string &text
    );
    void forwardPendingCursorLeft(fcitx::InputContext *ic, MsKeyHandle *handle);
    void resetHotkeyTracker(MsKeyState *state);
    bool handleUndoHotkey(fcitx::InputContext *ic, MsKeyState *state);

    fcitx::Instance *instance_;
    fcitx::FactoryFor<MsKeyState> factory_;
    ParsedSettings settings_;
    std::string configJson_;
    std::string syncPath_;
    int64_t primaryMtimeNs_ = -1;
    int64_t syncMtimeNs_ = -1;
    uint64_t configGeneration_ = 1;
    bool configSeen_ = false;
    bool configRejected_ = false;
    bool vietnamese_ = true;
    bool savedVietnamese_ = true;
    std::chrono::steady_clock::time_point nextConfigCheck_;
    std::chrono::steady_clock::time_point configRetryAt_;
    std::unique_ptr<fcitx::HandlerTableEntry<fcitx::EventHandler>> surroundingWatcher_;
};

class MsKeyFactory : public fcitx::AddonFactory {
public:
    fcitx::AddonInstance *create(fcitx::AddonManager *manager) override;
};

}

#endif
