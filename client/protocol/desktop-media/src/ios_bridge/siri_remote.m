// Borrows the physical Siri Remote's clickpad for the stream's pointer. Raw samples go to
// siri_remote.rs; Back and Play/Pause are left alone. tvOS only.
#import <GameController/GameController.h>
#include <stdbool.h>
#include <stdint.h>

typedef struct {
    void (*motion)(uint64_t generation, float x, float y);
    void (*button)(uint64_t generation, bool down);
    void (*lost)(uint64_t generation);
} NJSiriRemoteCallbacks;

// What was already down at arm; `Held` in siri_remote.rs.
typedef struct {
    bool button;
    bool finger;
} NJSiriRemoteHeld;

bool nj_siri_remote_available(void);
bool nj_siri_remote_arm(uint64_t generation, NJSiriRemoteCallbacks callbacks,
                        NJSiriRemoteHeld *held);
void nj_siri_remote_disarm(void);

// The armed controller and what it had before.
static GCController *gRemote;
static uint64_t gGeneration;
static GCControllerButtonValueChangedHandler gPreviousPressed;
static GCControllerDirectionPadValueChangedHandler gPreviousDpad;
static BOOL gPreviousAbsolute;
static BOOL gPreviousRotation;
static id gDisconnectObserver;

// A physical Siri Remote only: not a gamepad, and not the Control Center, Universal Electronics or
// coalesced remotes.
static bool nj_is_siri_remote(GCController *controller) {
    if (controller.microGamepad == nil || controller.extendedGamepad != nil) {
        return false;
    }
    // Arm and the initial held-state snapshot run on main. Do not take over a custom queue.
    if (controller.handlerQueue != dispatch_get_main_queue()) {
        return false;
    }
    NSString *category = controller.productCategory;
    return [category isEqualToString:GCProductCategorySiriRemote1stGen] ||
           [category isEqualToString:GCProductCategorySiriRemote2ndGen];
}

static GCController *nj_find_siri_remote(void) {
    GCController *current = GCController.current;
    if (current != nil && nj_is_siri_remote(current)) {
        return current;
    }
    for (GCController *controller in GCController.controllers) {
        if (nj_is_siri_remote(controller)) {
            return controller;
        }
    }
    return nil;
}

bool nj_siri_remote_available(void) {
    return nj_find_siri_remote() != nil;
}

void nj_siri_remote_disarm(void) {
    if (gDisconnectObserver != nil) {
        [NSNotificationCenter.defaultCenter removeObserver:gDisconnectObserver];
        gDisconnectObserver = nil;
    }
    GCMicroGamepad *pad = gRemote.microGamepad;
    if (pad != nil) {
        pad.buttonA.pressedChangedHandler = gPreviousPressed;
        pad.dpad.valueChangedHandler = gPreviousDpad;
        pad.reportsAbsoluteDpadValues = gPreviousAbsolute;
        pad.allowsRotation = gPreviousRotation;
    }
    gPreviousPressed = nil;
    gPreviousDpad = nil;
    gRemote = nil;
    gGeneration = 0;
}

bool nj_siri_remote_arm(uint64_t generation, NJSiriRemoteCallbacks callbacks,
                        NJSiriRemoteHeld *held) {
    nj_siri_remote_disarm();
    GCController *remote = nj_find_siri_remote();
    if (remote == nil) {
        return false;
    }
    GCMicroGamepad *pad = remote.microGamepad;
    gRemote = remote;
    gGeneration = generation;
    gPreviousPressed = pad.buttonA.pressedChangedHandler;
    gPreviousDpad = pad.dpad.valueChangedHandler;
    gPreviousAbsolute = pad.reportsAbsoluteDpadValues;
    gPreviousRotation = pad.allowsRotation;

    pad.reportsAbsoluteDpadValues = YES;
    pad.allowsRotation = NO;
    held->button = pad.buttonA.isPressed;
    // Off centre means a finger is resting on the pad.
    held->finger = pad.dpad.xAxis.value != 0 || pad.dpad.yAxis.value != 0;
    pad.buttonA.pressedChangedHandler = ^(GCControllerButtonInput *button, float value,
                                          BOOL pressed) {
      callbacks.button(generation, pressed);
    };
    pad.dpad.valueChangedHandler = ^(GCControllerDirectionPad *dpad, float x, float y) {
      callbacks.motion(generation, x, y);
    };
    gDisconnectObserver = [NSNotificationCenter.defaultCenter
        addObserverForName:GCControllerDidDisconnectNotification
                    object:remote
                     queue:NSOperationQueue.mainQueue
                usingBlock:^(NSNotification *note) {
                  if (generation != gGeneration || note.object != gRemote) {
                      return;
                  }
                  nj_siri_remote_disarm();
                  callbacks.lost(generation);
                }];
    return true;
}
