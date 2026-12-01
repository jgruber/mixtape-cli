// Mixtape — minimal Mixxx controller script.
//
// Mixxx loads this when the "Mixtape" preset is enabled on the
// "Mixtape In" virtual MIDI port. All we do is listen for one CC and
// call the library rescan control.

var Mixtape = {};

Mixtape.init = function (_id, _debug) {
    // nothing to initialize
};

Mixtape.shutdown = function () {
    // nothing to tear down
};

// Bound in Mixtape.midi.xml to CC 0x7E on channel 1.
// value is 0x7F when the Mixtape app wants a rescan.
Mixtape.onRescanTrigger = function (_channel, _control, value, _status, _group) {
    if (value === 0x7F) {
        engine.setValue("[Library]", "rescan_library", 1);
    }
};
