# Mixtape Mixxx controller script

A tiny Mixxx controller mapping that lets Mixtape tell a running Mixxx to
rescan its library without touching the GUI.

## What it does

Listens for a single MIDI CC on a virtual port:

- channel 1, controller `0x7E`, value `0x7F`  →  `engine.setValue("[Library]", "rescan_library", 1)`

That is the entirety of its logic. No knobs, no decks, no transport.

## Install (Windows)

The Mixtape installer places these two files into
`%LOCALAPPDATA%\Mixxx\controllers\`:

- `Mixtape.midi.xml`
- `Mixtape.scripts.js`

And creates a virtual MIDI port named **Mixtape In** (via `loopMIDI` or a
WinRT virtual device, TBD).

Then: open Mixxx → Preferences → Controllers → **Mixtape In** → enable →
pick **Mixtape** under "Load Preset" → Apply.

## Install (Linux)

Files go in `~/.local/share/mixxx/controllers/` (Mixxx 2.4+) or
`~/.mixxx/controllers/`. We'll set up a virtual MIDI port with ALSA's
`snd-virmidi` or `aconnect`.

## Why MIDI and not OSC

Mixxx has robust MIDI mapping. It has no first-party OSC server. A
community OSC backend exists but is not shipped in release builds.
MIDI is boring and works.
