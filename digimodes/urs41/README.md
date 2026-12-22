# urs41

**Vaisala RS41 radiosonde frames for microcontrollers, both ways.**

An RS41 is the small white box under a weather balloon. Once a second it sends its serial number, position, speed and sensor readings on 400 to 406 MHz. This crate is to turn a receiver's audio into those, and to build and modulate frames of your own.

Status: **the crate is complete for a first version.** On an RT-950 Pro it has read frames sent by a UV-K5 and those of a real sonde at a window nearby, and a separate sonde receiver has read its own; none in flight has been heard with it yet. Ferrite receives with it in builds with the feature `sonde` (MENU 0 4 9), and sends a frame a second while PTT is held there. It works out temperature, humidity and pressure. [PLAN.md](PLAN.md) has the format, the design, the phases and how to run the tests.

Written for [Ferrite](../../README.md), free firmware for the Radtel RT-950 Pro handheld. `no_std`, no allocation.
