# RS41 radiosondes: receiving and sending

The plan, first written against 0.9.18, and where it stands: what is written has been tested on the PC and in the simulator, and on the bench on an RT-950 Pro: [receiving](#the-first-try-on-a-radio) from a UV-K5, and [sending](#5-sending-from-the-radio-a-sonde-receiver-reads-it), with Dry TX on, into a sonde receiver beside it. A real sonde standing at a window nearby has been read as well; none in flight has been heard yet.

## What it adds

- **Receive:** open the screen on a sonde's frequency and see its serial, height, climb, speed and air temperature, and how far away it is and which way.
- **Send:** a frame of your own when you press PTT, on an amateur band or, with Extend TX on, on the sondes' own 400 to 406 MHz, carrying your callsign and, if you choose, your position. Another Ferrite radio decodes it, and any RS41 receiver should.

Left out: decrypting the military RS41-SGM (shown as "encrypted"), other sonde makes, ozone sensors' numbers (their text is kept), sending to SondeHub.

## What the other projects have

- Ferrite, [Hiram](https://github.com/RAD950-Mode/hiram), its sibling `RAD950-Mode/ferrite` and `RAD950-Mode/rad950` have no sonde code, in the files or the history. There was nothing to port.
- **From Hiram, the shape:** a `no_std` crate for the mode, its glue in files of its own (`decoders_hiram.rs`, `dsp_hiram.rs`), all behind a cargo feature that is off by default. This plan does the same with a feature `sonde`. A build without it stays as it is, and taking a new Ferrite release stays easy.
- **From Hiram, not the transmitter:** it steps the carrier through the BK4829's registers, up to about 6000 times a second. RS41 is 4800 bits a second with rounded edges, which needs several steps a bit.
- **From Ferrite, the parts:** ACARS for receiving (a decoder slot, a task, a list and a page), SSTV for sending (key up, play, unkey, stop), and the bench's `txtest`, which already sends 4800-baud Gaussian FSK from DAC1.

## The signal

| | | Known from |
| --- | --- | --- |
| Band | 400.15 to 406 MHz | [Vaisala's datasheet](https://docs.vaisala.com/api/khub/documents/D05BGowJDiIjOKiY7oTqaw/content) |
| Modulation | 4800 bit/s GFSK, deviation ±2.4 kHz; carrier within ±2 kHz, 9 times in 10 | the same |
| Gaussian | BT 0.5 | assumed: no source found |
| Timing | a frame a second: 320 alternating bits, then 320 bytes (0.6 s in all), or 518 bytes with add-on sensors | format notes, recording |
| Bits | bytes least significant bit first, whitened with a 64-byte sequence | real frames |
| Correction | two interleaved RS(255,231), 12 wrong bytes each | real frames |
| Fields | blocks of number, length, data, CRC-16 | real frames |
| Calibration | 816 bytes, 16 a frame: 51 s for all of it | format notes |

Two things that are easy to get wrong:

- The Reed-Solomon roots start at α⁰ and both message and check bytes run upwards. `ufx25::rs` uses the same field but starts at α¹, so it can't be reused as it is.
- The sonde's own frequency field stops at 410.24 MHz. A frame sent on 70 cm has to leave it 0; one sent in 400 to 406 MHz can fill it in.

Among the sources: the [format notes](https://github.com/bazjo/RS41_Decoding) (no licence stated: read for facts, nothing copied) and [ra-firmware](https://github.com/einergehtnochrein/ra-firmware) (BSD-3-Clause, no code copied). If someone brings code in from ra-firmware, its notice comes too.

## What was checked, and what wasn't

Checked on the PC, with a throwaway implementation that isn't in this repository:

| | |
| --- | --- |
| The format, by a Python model sharing no code with the crate (`tools/vectors.py`) | 40 different frames of two real sondes: every check byte and CRC agrees |
| The receiver idea below | 41 of 41 frames from a real recording (RS41-SGM, 41 s) |
| The first 67 tests | all pass with that implementation; 20 of 21 deliberate mistakes in it were caught, and the last one changes no output |

Checked with the code that is here (Dec 22, 2026), also on the PC:

| | |
| --- | --- |
| All 75 tests, with the real frames and the recording | pass; 41 of 41 frames of the recording |
| Deliberate mistakes | 66 of 67 caught; the last is caught by the check after it |
| Temperatures | those of a real sonde, by ra-firmware's own test values: -3.897 and 1.620 °C, to a thousandth |

**What the simulation says about the radio's audio.** Frames whole out of 20, with little noise and with more (8 dB under a long run's level, over 24 kHz):

| Audio passed | Little noise | Noise |
| --- | --- | --- |
| 2 Hz to 8 kHz | 20 | 20 |
| 2 Hz to 3.1 kHz (the chip's usual wall) | 20 | 20 |
| 2 Hz to 2 kHz | 20 | 0 |
| 50 Hz to 3.1 kHz | 20 | 20 |
| 100 Hz to 3.1 kHz | 20 | 20 |
| 200 Hz to 3.1 kHz | 7 | 5 |
| 300 Hz to 3.1 kHz (voice's high-pass in) | 0 | 0 |

So the 3.1 kHz wall is no obstacle, and AF route 9 with the wide decimator can wait. **The low end decides it:** the receiver must be in the data set-up (`DATA_RX_AF`, high-pass off), as APRS is. Our own transmitter needs the same care: see [Sending](#sending).

Not checked:

- **The radio's own bits.** Its low end is known, and is worse than this table's limit: see [the first try on a radio](#the-first-try-on-a-radio). The rest is in [Bench](#bench).
- **A real sonde of the newest kind:** see [the newest sondes' blocks](#the-newest-sondes-blocks).

## How it works

### Receiving

```
UHF chip, FM, data set-up -> ADC -> 24 kHz -> urs41::Bank     -> raw frame -> task: rs::correct -> Frame -> screen
                                              (DSP task, 8 ms blocks)         (thread executor)
```

- **Finding the header:** at every sample, the last 64 bit-averages are correlated with the header's 64 bits, normalised by their own mean and spread. That needs no gain, no frequency offset and no polarity, and gives the bit timing, the level and the offset in one go. A start is a correlation over about 0.72.
- **Reading bits:** early against late samples nudge the timing; the offset is followed slowly. The length byte says 320 or 518 bytes even with three bits wrong.
- **A new header always wins** over the frame being read, so a cut frame can't hide the next one.
- **Three receivers at once** (`bank.rs`), each behind its own filter of 31 taps: none, and one for each of the two boards measured. The radio's audio stage smears a bit over the next ones and leaves a second, upside down, behind it; the filter undoes that. The clearest reading of a frame is given, once.
- **Then one alone.** The filter belongs to the radio, not to the sonde. So once one gave the clearest of three frames in a row, it listens alone, for a third of the work. All three are back after 3 s without a frame, or with the first frame that is too blurred to be a safe read (0.15 or more). So a weak signal always has all three.
- **Correction happens in a task**, as FX.25's does: up to about a million instructions a block there, too long for the DSP task's 8 ms.
- A frame that can't be corrected still shows any block whose own CRC is good.

### Sending

```
PTT -> checks -> Telemetry::write -> whiten -> key up (data filters) -> Modulator at 48 kHz -> DAC1 -> mic input -> unkey
```

- DAC1, with the chip's transmit audio filters bypassed and its soft limiter off, as the bench's `txtest ... bypass`; put back at the unkey. The `data` set-up that APRS uses is only flat from 250 Hz up.
- With them bypassed the way to the air is known (`txeq.rs`): it turns the signal over, falls from 168 Hz up, and passes nothing below 35 Hz. The modulator undoes all three, and `amp` 1148 is then ±2.4 kHz.
- **A radio chip's receiver is stricter than ours.** It decides each bit by a fixed level and matches the header bit for bit, while `urs41::Receiver` follows the signal. So the test that counts is `a_strict_receiver_reads_it`: how far the worst bit is from being read wrong.

| At a strict receiver | Worst bit |
| --- | --- |
| a real sonde | 1,429 Hz clear |
| ours | 1,053 Hz clear |
| ours, a radio whose parts are 20 to 30% off | 744 to 1,098 Hz clear |
| the 168 Hz fall not undone | 1,371 Hz on the wrong side |
| the 35 Hz coupling not undone | 501 Hz clear |

- These come from one bench radio's measurements (the black RT-950 Pro) and a simulation. An RM-08's may differ.
- The sensors are made up (`urs41::dummy`): always 21.0 °C, 45 % humidity, 1000 hPa and a 3.0 V battery, with a made-up calibration that gives those, a piece a frame. The satellites' blocks are zeros. Every block keeps a real sonde's place, because some decoders look only there.
- The BK4829's own FSK modem is a fallback: 4800 baud on it is undocumented and unmeasured.

### The newest sondes' blocks

Some sondes send other blocks since 2025: those of firmware 0x50DD, by one decoder's account. Added both ways, from what three decoders say of them (facts only). No recording of such a sonde was at hand.

| Block | Bytes | What it has | How sure |
| --- | --- | --- | --- |
| 0x82 | 38 | place and movement as the first 18 bytes of 0x7B; year (2 bytes), month, day, hour, minute, second, hundredths; 12 bytes not known | place and date: all three agree. The date is GPS time to one, UTC to another |
| 0x83 | 41 | a bit for each satellite, half a byte for how each does | one has the bits from byte 4 on; another counts those of bytes 18 to 21 |
| 0x7F | 27 | 0x7A without pressure | all three agree; it is the RS41-SGM's, in the modes that aren't encrypted |
| 0x96 | 10 | not known | |

- **Receiving:** place, movement and temperature come from either block. 0x82 counts no satellites, so only zeros are no fix. 0x83 isn't read: nothing on the screen needs it, and its layout isn't settled. A position block of another number or length still shows as "not readable".
- **Sending:** # on the Send page changes between the usual blocks and these; the usual ones at each power-on. A frame of the newest kind has 0x79, 0x7F, 0x82 and 0x83, to try all of them at once: no sonde is known to send just that. Its date is GPS time, and its satellites have numbers that both ways of counting find.
- **Checked on the air (Dec 29, 2026)** with frames made here and sent by a UV-K5 at its lowest power, ten a run: a separate sonde receiver read 19 of 20 of the newest kind and 10 of 10 of the usual, with the same place, height, speed, course, climb, satellites, time and 21.0 °C in both. So the two agree on the format. **Only a real sonde can show that they are right.**
- **By an RT-950 Pro (the same day, a test image worked from a computer):** it sent ten of the newest kind, a second apart, each after 50 ms of carrier, with Dry TX on. The sonde receiver read nine, all but the first, with the place, height and 21.0 °C sent; the radio didn't know the time, so the date was GPS time's first, in 1980. And it received ten from the UV-K5 and read all ten, with the right place, height and climb on its own page.

### When sending is allowed

- **Only on PTT**, on the sonde screen. A press sends one frame; holding it sends one a second until release, BACK or the timeout. No beacon.
- **Extend TX off:** the region's amateur bands from 144 MHz up.
- **Extend TX on:** 400 to 406 MHz as well (for tests in a closed environment). Nothing else opens: elsewhere a sonde frame keeps to the amateur bands.
- **The distress frequencies stay shut.** Ferrite never lets a data transmission key at 405.975 to 406.125 MHz (TX-3, TX-35), so the usable part ends just under 405.975.
- **At the slot's power,** as SSTV: Low, Mid or High from MENU 2, turned into drive by the calibration's row for that frequency. The mode never picks a level of its own, and the Send page says which one it uses. A new level applies from the next frame. The duty limit and Dry TX work as for any key-up.
- **Your callsign is the serial**, from the APRS callsign setting; without one, `Refusal::NoCallsign`. A serial shaped like a real sonde's (a letter and seven digits) is refused.
- **Position off by default**, and off again at each power-on, with the screen saying what the frame will carry.

In 400 to 406 MHz a false sonde can mislead forecasters and the people chasing real ones, so that part is for a screened room or a dummy load. The firmware can't tell; Extend TX is the person saying so.

## Phases

Each ends with its tests green. `cargo test -p urs41` runs them all; the names are the tests'.

### 1. The frame (done)

`lib.rs`, `rs.rs`, `frame.rs`, `build.rs` (all but `serial_from_callsign` and `from_lla`).

- Green: all of `codec.rs`; in `telemetry.rs` the status, measurement, time and position tests, `encrypted_sondes`, `absurd_positions`; in `encode.rs` the builder and telemetry tests; `fuzz_rs41_frame`.
- `Position::lla` needs arctangent and square root without `std`. Try f32 first (`ferrite_core::sat::fmath` has them); the tests allow 3 m.

### 2. The receiver (done)

`receive.rs`.

- Green: all of `receiver.rs`; `fuzz_rs41_audio`.
- The search passes over the sample after a hopeless one: the same frames decoded in simulation, and much less work.
- Checked: 41 of 41 frames of the real recording; 40 of 41 deliberate mistakes in phases 1 and 2 caught, and the last one is caught by the check after it.
- Still to do: a `tools/cpu-bench` as the other crates have. The figures in [Cost](#cost) are from one that isn't in the repository.

### 3. Receiving on the radio (done)

The cargo feature `sonde`, off by default. A build without it has the same screens, commands and memory as before, and about 220 bytes more flash; the text pack grows by the menu row's help line. `tools/mkbtf.sh tx sonde` builds an image with it.

**MENU 0 4 9** (0 3 9 is the RM-08's Bluetooth) opens the list and starts the receiver; leaving stops it.

- **Frequency:** the active slot's when it is in 400 to 406 MHz, else the last one since power-on, else 403.000. ◀▶ step 10 kHz; digits type one, there or in an amateur band from 144 MHz up. It isn't stored, so the saved settings keep their layout.
- **List:** up to six sondes, in the order they were first heard, so the highlight never moves by itself. A seventh takes the place of the one silent longest.
- **Page (OK):** the way there from your own place, and the angle up while your own height is known (a 3D fix, or the height entered with the fixed position), its height and climb, highest point, speed, position, last heard, the last ten seconds, air temperature, humidity, pressure, model. What can't be known is said ("no GPS fix", "encrypted", "not readable"), and an old position is marked as old.
- **On HF or in Low Power Mode it can't listen,** and the empty list says so. The antenna relay is the active slot's; this mode never moves it.

| Where | What |
| --- | --- |
| `ferrite-core/src/decoders.rs` | `Decoder::Sonde`, `Claim::Sonde`, `Found::Sonde`, each step in its own `#[inline(never)]` function |
| `ferrite-core/src/sonde.rs` | the sondes heard, their ages and highest points; correction and calibration |
| `ferrite-core/src/sat/look.rs` | `Observer::look_at`: azimuth, elevation and range of an earth-fixed place |
| `firmware/src/tasks/dsp.rs` | `DspCmd::Sonde`; a frame waits in a row of the SSTV picture's ring, which is idle then |
| `firmware/src/tasks/sonde.rs` | the UI task's side: starts and stops the decoder, takes the frames; they are corrected there |
| `firmware/src/tasks/radio/sonde.rs` | as `radio/acars.rs`, but the UHF chip in wide FM with the APRS slot's data set-up |
| `ferrite-app/src/sonde.rs`, `screens/sonde.rs` | the frequency, the made-up sondes, the list and the page (one drawing for all three layouts) |
| `sim/src/fake.rs` | a rising sonde on 403.000 MHz, a frame a second |

| Test | In | Checks |
| --- | --- | --- |
| `sonde_claims_the_slot` | `ferrite-core` | the claim swaps the decoder in and back out, within its room; a frame goes from audio to the list |
| `look_at_an_earth_fixed_place` | `ferrite-core` | straight up, the horizon, due north, 180° longitude |
| `sonde_list`, `the_seventh_sonde`, `damage`, `where_it_is`, `the_clock_starts_again`, `the_last_ten_seconds`, `log_ram` | `ferrite-core` | one row a serial, who makes room, damaged frames, places lost and found, the 49-day clock, what came in each second, the list's size |
| `sonde_uses_the_data_setup` | `ferrite-radio` | voice filters, noise gate and AFC off; the UHF chip; no relay |
| `screens/cov/sonde.rs`: `sonde_screens`, `the_angle_needs_our_height` and others | `ferrite-app` | every state on the page, units, ages, the frequency, HF, Low Power Mode, the GPS, whose height the angle up is from |
| `fuzz_sonde_screen`, `sonde_clock` | `ferrite-app` | frames, keys and time in any order; a clock that jumps |
| `radio_activity.rs` | `ferrite-app` | the mode starts and stops as the others do, under random use |
| `sonde_frame`, `sonde_audio` | `fuzz/fuzz_targets` | the coverage-guided versions |
| `sondes`, `sondes_match_their_goldens` | `sim/tests` | the whole way through the menus; pictures on the three layouts |

Checked (Dec 22, 2026): the whole host suite with `sonde` on the RT-950 Pro (3,123 tests), the RM-08 (3,165) and Ferrite XL (3,119), and without it (3,104); lints; the UI tests on the RT-950 Pro's and the RM-08's simulators; the image checks of `tools/mkbtf.sh`. The two fuzz targets ran about 11 million inputs through a stand-in runner; `tools/fuzz.sh` itself needs cargo-fuzz.

Changed from the plan while writing it: the list was to be newest first; a late frame can't happen (one receiver, one frame at a time), so its test was dropped; battery and satellites aren't shown, to save memory.

#### The first try on a radio

On Dec 29, 2026 a UV-K5 sent RS41 frames at its lowest power to an RT-950 Pro and a sonde receiver beside it. **With the three faults below mended the RT-950 Pro read 90 of 90** (nine runs of ten; the sonde receiver read 85 of the same 90), at some 14 dB above the noise. Before, it found nearly all and could read none:

1. **The audio was too loud.** At stock's receive level (REG_48 0xB2BF) 12 to 22% of the converter's samples were at its limit during a frame, none between frames. Mended by `RxSetup::soft`: 12 dB less (0xB13F) on the sonde screen only, back to stock's with the next tuning. After it, none were; 10 of 10 frames were found, twice, and still none read.
2. **The audio stage changes the signal more than was known.** The bench log's two coupling high-passes, 450 and 220 Hz (R16), aren't all of it. The answer to an impulse, worked out from frames whose bits were known, has a low end near three high-passes at 754, 183 and 183 Hz, is flat to 2.8 kHz, then 10 dB down at 3.2 and 20 at 3.4. The first try at undoing it put back only the low end, for the two known high-passes, and made a recording worse: about 80 wrong bits a frame, against 28 with nothing done. Mended by a short filter for each board (`bank.rs`).
3. **The battery's reading takes samples out of the audio.** A reading takes 25 us, a sample is due every 21, and eight in a row every 2 s cost 4 to 6 samples of the decoder's: about one bit, and every frame it falls in. Every second frame of the recording had such a gap, each some 80 bits later in the frame than the last, as a reading each 2.0 s and frames 0.993 s apart make it. Putting the samples back made all four readable. Mended in `hal/audio.rs` (`between_samples`): each reading starts right behind a sample and lets the next one through.

A radio gives no sign of a missing sample, so the test image counted them by the clock: none in the 90 frames. (The count falls steadily by 3.2 a second, for a reason not looked into; a gap would be a jump.)

| On the air, ten frames a run | Runs | Read | Wrong bytes in each half of a frame, of the 12 that can be corrected |
| --- | --- | --- | --- |
| Filters for a guessed answer (high-passes and an eighth-order low-pass at 2,780 Hz) | 3 | 30 of 30 | 4.1 on average, 11 at the most |
| A filter learned from that radio's own frames | 4 | 40 of 40 | 2.6, 8 |
| **The filters it has now**, made for the measured answer | 2 | 20 of 20 | 1.9, 6 |
| REG_47's route 9 and our low-pass at 8 kHz, first filters, at the same level and 7 dB softer | 2 | 0 and 4 of 20 | past correcting in most |

- **The filters are made by `tools/rs41shape.py`** from the measured answer, for its parts and at 0.8 and 1.25 of them; the second one for the bench's high-passes with the same top. With noise added to a recording until the first filters read 1 of 10 frames, these read 7.
- **Later the same evening it read 57 of 60** (six more runs with those filters, of both kinds of [blocks](#the-newest-sondes-blocks)). The first three were as clear as before, 30 of 30; the last three less so, 27 of 30, with some 5 wrong bytes in each half, at the same signal level and with no sample missing. The reason isn't known; the desk's noise changes.
- **With the filters built into the image,** not loaded from a computer: 10 of 10, with 5.1 wrong bytes in each half and 11 at the most, so no clearer than those last three.
- **One filter alone, checked with what the radio had recorded** (24 kHz from its 12 kHz audio): the same frames read as with all three, in four recordings (two of them from before the audio was right, with none to read), and 774 of 1,200 either way in the best one with eight levels of noise added, from none lost to all lost.
- **The everyday image on the RT-950 Pro, one filter alone once it has proved the best (the same day):** 10 of 10 of the newest kind from the UV-K5 at its lowest power, no key pressed. In the run before, 9 of 10 were read, each with the right place, height and climb on the sonde's page; the tenth went missing as MENU opened that page.
- **A key press cost a packet: the key's tone (Dec 29, 2026).** For it the chip's audio is muted for some 90 ms, and that is the audio the decoder listens to; a frame takes 600 ms, and so long a gap is more than can be put right. With a key pressed during each of ten packets nine were found and five could be read; with the key tone switched off, all ten. The sonde receiver read all ten both times. A test image then compared three ways, ten packets each from the UV-K5 at its lowest power, a key pressed during each:

  | The key's tone | Found | Read | Heard |
  |---|---|---|---|
  | As every beep: the chip muted | 10 | 4 | the tone |
  | The chip not muted | 10 | 10 | the tone and a burst of static: the speaker is on for the tone, and the channel with it |
  | None | 10 | 10 | nothing |

  So there is no key or refusal tone while a sonde is listened for, as there is none over audio already playing (`audioout::beep_plays`); the alert tone still sounds, and still costs the packet it falls in. On the RT-950 Pro with that in the everyday image (Dec 30, 2026): ten of ten read, a key pressed during each.
- **Route 9 goes past the chip's low-pass near 3 kHz but gains nothing:** with a filter learned for it, 5.1 wrong bytes in each half, against 2.2 for the ordinary route's.

**A real sonde** (Dec 30, 2026): an RS41-SGP at a window, with an RT-950 Pro nearby, the everyday image on it. While it was watched a frame a second was read (36 in some 38 s, and all of the last ten seconds), with its position, model, temperature, humidity and pressure. It showed one fault: with no GPS fix and the fixed position standing in, the angle up was worked out from 0 m, 37° for a sonde about as high as the radio. That position's own height counts now, and without one the page gives no angle.

**Not known yet:** a sonde in flight; a signal near the noise; whether 12 dB softer is the best level; how a third radio's board differs.

| Test | In | Checks |
| --- | --- | --- |
| `through_the_boards` | `urs41` | both boards, their parts off either way, either polarity: the receiver alone reads few, the bank all, each once |
| `a_bank_on_whole_audio` | `urs41` | audio that lost nothing, blocks of any size, long frames |
| `a_frame_says_who_read_it` | `urs41` | the filter meant for a board is the one that reads it |
| `the_best_one_listens_alone` | `urs41` | alone from the third frame on, none lost; all back after 3 s of nothing, not before; then another board's frames, from the first on |
| `a_change_while_one_listens` | `urs41` | the audio turns into another board's, or whole, at once: every frame read from 3 s later on |
| `a_weak_one_is_heard_by_all` | `urs41` | near the limit all three listen throughout |
| `no_key_beep_while_a_sonde_is_listened_for` | `ferrite-core` | no key or refusal tone while a sonde is listened for, the alert tone still; nothing while keyed |
| `a_wandering_low_end`, `shapes_fit` | `urs41` | the wander it stands; the filters' sums fit in 32 bits |
| `fuzz_rs41_audio` | `urs41` | the bank too |
| `soft_audio_goes_with_its_setup` | `ferrite-radio` | the softer level never stays for a voice slot, whichever way it is tuned |

### 4. The modulator (done)

`modulate.rs`.

- Green: `loopback`, `through_the_radios_transmitter`, `preamble_length`, `time_on_the_air` and the three `modulator_*` tests in `encode.rs`.
- Its Gaussian pulse was in `ferrite_core::txtest`, in bench builds only. It is now `udsp::gauss`, and both use it; the bench's GMSK is the same, sample for sample.

### 5. Sending from the radio (a sonde receiver reads it)

In builds with `tx` and `sonde`. On the sonde screen, # opens the Send page and PTT sends from any of its pages.

- **The Send page** says what a frame will carry: serial, power, position, time, and how many have gone since power-on. OK switches the position on and off. When it can't send it says why and what to do.
- **Each frame is a key-up of its own,** as a real sonde's bursts are: 0.1 s of plain carrier and 0.6 s of frame, each second. So a change of power or frequency counts from the next one, and the receiver listens in between.
- **The audio stage (PB8) and the audio line (DAC1, through the switch PC12) are made ready before the key-up.** Switched on, the stage moves the carrier about for some 100 ms (longer after a long time off: the eleventh build), and a receiver that tunes itself once, at the preamble, loses the frame. The line has to charge after a while off, and until then its first bit is a jolt that spoils the frame. Every data key-up used to switch it on last, with the carrier already up. Now a mode can ask for it first:
  - `Req::stage_first` puts a step (`Act::StageReady`) at the front of the key-up's plan, after the mute: the stage on, the line on and silent (`audio::line_ready`), then `STAGE_READY_MS` (150 ms), with nothing on the air. The playback takes the line over. If none comes, the unkey switches it off (`audio::line_off`): left on, it would keep the microphone off the next voice key-up.
  - It is one number in one place (`ferrite-core/src/path.rs`), not a wait in each mode.
  - Only the sonde's frames ask for it. APRS and SSTV start with flags or a leader, and 150 ms between finding the channel free and the key-up would cost APRS collisions. Their first key-up has the same jolt from the line, in the flags or the leader; not measured.
  - Why 150 ms: the limit is between 66 and 88 ms. After up to 11 s of rest, 150 ms puts the carrier within 0.1 kHz of where it is with the stage kept on (the fourth build, below). **After a longer rest 150 ms is too short for the stage** (the eleventh build): the first frame is some 0.1 kHz high after 46 s, 0.3 after 5 minutes and 0.4 after 9. With the stage kept on, or on 2 s before, it is right after 46 s. After 5 minutes and more no time before the key-up is long enough (the thirteenth).
  - BACK pressed during the wait comes too late to stop that key-up: it ends within milliseconds, but a little carrier goes out. (A PTT let go sends its frame, as always.)
  - **On the air with the stage alone made ready, the line on with the first bit (Dec 24, 2026; the same radio and receiver, Dry TX on, weaker than before at -48 to -66 dBm):** PTT held for 79 frames, one a second: all 79 read, the carrier within 0.13 kHz from the lowest to the highest. A single frame after 46 s of rest was read too, 0.2 kHz lower.
  - **But the first frame since power-on was lost,** all three times it was sent that way (twice with the receiver listening for certain). With 200 ms or 100 ms of carrier first it was read both times. The eighth build, below, found why, and the line is now made ready too.
  - Of four more sent some minutes later, one wasn't read. It was on the air as the receiver's window ended, most likely early enough to be heard. It came after 8 minutes of rest, so the line, below, is the likeliest cause.
  - **With the line made ready too, as it is now (Dec 25, 2026):** the big jolt was gone in all 8 first frames after a power-on, and 4 of the 6 that the receiver could hear were read. The ninth build, below. With 200 ms of carrier first the rest of it was gone too (the tenth); the carrier then reads 0.2 to 0.4 kHz lower, by that carrier itself and not by a fault (measured in the eleventh).
- **Before that, 200 ms of plain carrier came first.** It worked, but gave the stage time on the air instead of before it.
- **On the air (Dec 23, 2026):** an RT-950 Pro at 402.5 MHz with Dry TX on, into a sonde receiver beside it, at -32 to -49 dBm. Before the wait it read about one frame in several hundred. Then, with the wait changing from frame to frame:

| Wait | Frames read | Carrier still too low as the frame starts |
| --- | --- | --- |
| none | 0 of 17 | not known: none was read |
| 100 ms | 17 of 17 | 0.7 kHz |
| 200 ms | 17 of 17 | 0.26 kHz |
| 300 ms | 17 of 17 | 0.1 kHz |

  - With 200 ms the next frame always went out on time. (300 ms can't be told from this.)
  - The two radios were 1.9 kHz apart once settled, and it read those as well. On a computer, that receiver's own driver and RS41 decoder behind a stand-in for its radio chip gave up at 1.6 kHz: the stand-in is stricter than the chip.
  - Not tried: further away, and at Low, Mid and High power. (A second receiver: after the thirteenth build, below.)
- **It's the audio stage (PB8) being switched on that moves the carrier.** Tried on Dec 24, 2026 with the same two radios, Dry TX on, at -34 to -88 dBm. Four trial builds sent several kinds of frame in turn. The filter is the chip's transmit DC filter, REG_7E bits 5:3: 7 as always, 0 off.

First build, twelve kinds, 120 frames in two presses:

| Frame | Read | Carrier as the frame starts, against where it settles |
| --- | --- | --- |
| as before, 100 ms of wait | 10 of 11 | -730 Hz |
| as before, 200 ms | 10 of 10 | -280 Hz |
| playback 100 ms late, then 100 ms | 10 of 10 | -270 Hz |
| audio line (DAC1, PC12) kept on between frames, 100 ms | 10 of 10 | -580 Hz |
| audio stage (PB8) kept on between frames, 100 ms | 10 of 10 | +110 Hz |
| REG_40 at 0.595 of the deviation, samples 1.68 times larger, 100 ms | 10 of 11 | -420 Hz |
| line and stage kept on, filter 5, no wait | 10 of 10 | +100 Hz |
| line and stage kept on, filter 4, no wait | 10 of 10 | +10 Hz |
| line and stage kept on, filter 2 and then 7, 60 ms | 9 of 9 | 0 (taken as settled) |
| filter 6, 100 ms | 7 of 9 | -720 Hz |
| filter off, 100 ms | 10 of 10 | +910 Hz |
| filter off, 200 ms | 10 of 10 | +720 Hz |

Second build, six kinds, 127 frames in three presses. The first frame of each press is left out here:

| Frame | Read | Carrier as the frame starts, against where it settles |
| --- | --- | --- |
| as before, 100 ms of wait | 20 of 20 | -750 Hz |
| as before, 40 ms | **6 of 20** | +370 Hz, of the six read |
| stage kept on, no wait | 21 of 21 | +130 Hz |
| stage and line kept on, no wait | 22 of 22 | +280 Hz |
| stage and line kept on, 100 ms | 21 of 21 | +80 Hz |
| stage kept on, filter off, 100 ms | 20 of 20 | +610 Hz |

Fourth build, 21 kinds, 116 frames in one run of 12 minutes. (The third asked the same, and its log broke off after 35 frames. Where it adds something, it is named.) Here the stage goes on some time before the key-up, with nothing on the air, and the frame has no wait after it. The carrier is against that of a frame with the stage kept on and no wait:

| Stage on before the key-up | After a rest of | Read | Carrier as the frame starts |
| --- | --- | --- | --- |
| 50 ms | 1 s | **1 of 6** | +790 Hz, the one read |
| 75 ms | 1 s | 8 of 8 | +300 Hz |
| 100 ms | 1, 4 and 11 s | 16 of 16 | +160 Hz |
| 150 ms | 1, 4 and 11 s | 16 of 16 | +60 Hz |
| 200 ms | 1, 4 and 11 s | 14 of 14 | +40 Hz |
| 300 ms | 11 s | 3 of 3 | -50 Hz |
| 200 and 400 ms (the line on only with the first bit, which makes it low: the eleventh build) | 45 s | 5 of 5 | -310 Hz |
| kept on since the last frame, five kinds | | 38 of 38 | |
| with the key-up, then 100 ms of wait | 1 s | 7 of 7 | -950 Hz |
| with the key-up, then 200 ms of wait | 45 s | 3 of 3 | -620 Hz |

  - **A frame needs no wait on the air if the stage goes on early enough,** with the carrier still off. After rests of 1 to 13 s none of 73 was lost (third and fourth builds) with 75 ms or more before the key-up; 75 ms was tried after 1 s only. After 45 s or more it is 5 of 6: the third build's very first frame, 200 ms, was lost while the receiver was listening, most likely for the reason the eighth build found.
  - **The limit** is between 66 and 88 ms from the stage going on to the frame's start: 0 of 9 read at 63 to 66 ms, 8 of 8 at 88 to 91, and the only two between, at 74 and 76, were read. This is for this receiver and a strong signal.
  - **The radio is ready about 11 ms after a key-up.** Frames mostly start 10 to 15 ms after it, or 28 to 36 (most likely when the screen is being drawn just then). Of those within 15 ms, 77 were read, and the only ones lost, but for that first frame, had the stage on too late.
  - **The steady offset comes up after the key-up,** most likely, with a time constant of about 25 ms. With the filter off, frames starting at 11 ms are some 220 Hz lower than those at 30 ms, and nothing changes from about 60 ms on. With the filter on the difference is smaller, so it is in the audio, not the PLL.
  - **After 45 s of rest** the frames with the stage on early were 200 to 400 Hz lower, and the next one, 2 s later, was as always. It is the radio, by its audio line, which came on only with the first bit here. In the eleventh build, after the same 46 s, the carrier was low that way, high with the stage and the line on 150 ms before, and right with the stage kept on.
  - The settled place was worked out, not measured: give or take 50 Hz. Differences between kinds are good to about 20 Hz. A higher reading is a higher carrier: frames sent 2 kHz lower on Dec 23 read 2.0 kHz lower.
  - **The wait isn't a limit of the radio.** With the stage on since the frame before (0.9 s or more), a frame needs no wait after its key-up, at the usual filter: 43 of 43 in the second build, 10 of 10 in the fourth (and 8 of 8 with the filter off). The stage alone is enough between frames in quick succession; after a longer pause the line matters too (the eighth build), and with the line early the stage's own time does (the eleventh). "No wait" still has 10 to 36 ms of carrier, as measured in the fourth.
  - **When the stage is switched on with the key-up,** the carrier is above its place at 40 ms, well below it at 100 ms, and then comes up. So it doesn't simply start low. It isn't the PLL: the dip shrinks with REG_40, so it is in the audio ahead of that.
  - **Why frames with 40 ms are lost:** most likely the carrier moves by 1 kHz or more after the receiver has tuned itself, which it does once, at the preamble. Being off by itself does no harm: at -750 and at +610 Hz every frame was read. In none of the 14 lost did the receiver get past the header.
  - **The line's part is small between frames in quick succession** (after a longer pause it isn't: the eighth build): switched as the frame starts, it lowers it by 150 Hz.
  - **The best explanation, fitted to both builds but not proven:** the stage pushes the carrier up for some 100 ms, and for longer or by more the longer it was off. The filter (about 80 ms, starting empty at each key-up) takes that for a DC level, and goes on subtracting it when it has gone. There is a steady offset of 0.6 to 0.7 kHz too, which the filter hides. A push that dies away from the start, as thought after the first build, doesn't fit the frames with 40 ms.
  - **First frames of a press (second build):** two of three were read, both after 100 ms, at -600 and -660 Hz. The third came while the receiver was setting itself up again. It is deaf for about a fifth of the time then, so a first frame can be lost whatever the radio does.
  - **Not known:** the push's shape in its first 60 ms; what makes the steady offset; why two frames with filter 6 were lost.
  - **Not tried:** 75 ms after more than 1 s of rest, and 100 ms after 45 s; a weak signal; other receivers; with the PA on; what the stage does to the radio's own receiver and microphone if it stays on (what it does for sending: the eleventh build).
  - Every other data key-up still switches this stage on after the carrier, so those carriers should move the same way. By the code they shouldn't suffer: they send tones, or a lead-in first. Not measured.

Eighth build (Dec 24, 2026): one press, 149 frames, to find why the first one is lost. Before some frames it made one thing again as it is after a start. "Emptied" is the audio line (DAC1 on PA4, through the switch PC12) held at 0 V for a second. Every frame but the last two rows' had the stage on 150 ms before the key-up, and the line on with its first bit unless the table says otherwise:

| Before the frame | Read |
| --- | --- |
| nothing, after 2 to 4 s | 81 of 81 |
| nothing, after 46 s | 5 of 5, 0.4 kHz lower |
| nothing, the line on together with the stage | 7 of 7 |
| a key beep; the chip set up anew | 7 of 7 each |
| **line emptied** | **0 of 7** |
| **line emptied, chip set up anew, key beep** | **0 of 7** |
| the same three, but the line on together with the stage | 7 of 7 |
| line emptied, then a restart | 0 of 3 |
| the same, but the line on together with the stage | 4 of 4 |
| line emptied, chip set up anew, key beep, but 200 ms of silence on the air first | 7 of 7 |
| line emptied, then a restart, but 200 ms of silence on the air first | 4 of 4 |

  - Not in the table: the run's very first frame, after the radio was switched on, lost with the receiver listening; and frames 140 (a restart) and 141, lost when it may not have been.
  - **The audio line decides whether these are read.** (Every kind but those with 200 ms of silence had the stage on for the same 150 ms, and none kept it on, so this build couldn't show the stage's part.) Something beyond PA4, most likely a series capacitor before the chip's audio input, has to charge. Switched on with the first bit, the line makes a jolt that spoils the frame. Switched on some 160 ms before it, with the carrier still off, it does no harm.
  - **Measured in the radio:** the chip's audio level (REG_64), 10 ms and more into the frame, was 560 to 872 in every frame read without the 200 ms. In the lost ones it was at least 7992, the most a frame could report, and 4856 in the very first. With 200 ms of silence first it was as high, but the silence took it. PA4 itself read 1.6 V before every frame, emptied or not, so it can't tell.
  - **A restart alone wasn't tried:** all twelve had the line emptied first.
  - **It is graded, and the level and the carrier go together.** Compared on Dec 25, over the 67 frames read whose line came on with the first bit: r = 0.93, some 3.4 Hz a unit of level. (The 7 after a key beep are left out: their level was 800 to 872 with the carrier as always, and with them r is 0.57. The eleventh build parts the two as well, so the level alone doesn't tell how far off a frame is.)

    | Frame, the line on with the first bit | Level | Carrier as read |
    | --- | --- | --- |
    | ordinary | 684 | 2153 Hz (28) |
    | the next one, 2 s after a frame whose line had been emptied | 615 | 1944 Hz (28) |
    | after 46 s | 576 | 1721 Hz (5) |

    - So a line that has been off a while spoils a frame's start a little, and an emptied one a lot; the radio's own reading moves too, so it is the radio's audio and not the receiver or the frequency generator. The third frame after an emptied line is as always.
    - **The line on 150 ms early takes both away:** level 680 to 688 and no low carrier in all 18 frames that had it, 11 of them right after the line was emptied. All came within 9 s of the frame before; after a longer rest something else is left, and high (the eleventh build).
    - One capacitor that charges through one path doesn't explain all of it: the frame right after the emptying, its line on for 160 ms, was as always, and the one 2 s later was low.
  - **The cure for the line, now built in:** the line on at mid-scale when the stage goes on, in the same 150 ms.
  - **Not known then:** whether the cure saves the first frame after a real power-on (the ninth build tried it). Still not known: how fast the line empties by itself; how short the lead can be; how exactly the jolt spoils a frame; other radios.

Ninth build (Dec 25, 2026): the first frame after a real power-on, sent by exactly the everyday code with the cure. The radio off for minutes, on, one press of PTT, three frames; the second and third both report what the chip measured during the first. Eight power-ons, one of them after some 10 minutes:

| First frame after a power-on | Before the cure | With it |
| --- | --- | --- |
| level in the chip (REG_64; some 700 is normal) | 4856, measured once | **856 to 1216, all 8** |
| read, of those the receiver could hear | 0 of 2, and a third perhaps heard | **4 of 6** |

  - **The big jolt is gone.** The other two of the 8 went out in the receiver's deaf time, by 40 ms and more.
  - **The reads alone don't prove that the cure helps:** 4 of 6 against 0 of 3 could be chance (p = 0.12), and the builds before differed in more than the line. The eighth build's emptied line (0 of 14 against 7 of 7) and the level are what does.
  - **Two were lost with the receiver listening, and neither loss is explained.** One was found by its header but came damaged, with the lowest level of all (856). The other's header was never found, at full signal, with 100 ms of the window left (1216). The levels of the four read lie between (1064 to 1208), so the level doesn't tell which are lost.
  - **Something small is left** that wasn't after one second at 0 V in the eighth build (680 to 688 there). 2 minutes and 10 minutes off gave the same. The carrier of the four read was 120 to 335 Hz above that of the frames after them, which alone does no harm.
  - **What is left is most likely the audio stage's rest,** and nothing special to a power-on. The eleventh build has the same high carrier and level after 5 and 9 minutes with the radio on, and here the four carriers rise with the time since the frame before: +122 Hz after 140 s, +152 after 142, +183 after 167, +336 after 278. One doubt: by the code the start's sound has the stage on for some 1.4 s, which should have helped.
  - **REG_64 holds its peaks** for some tens of ms, so a reading says how high the level was up to then, not what it is.
  - The tenth build, below, tried the next thing: a little carrier first.

Tenth build (Dec 25, 2026): the ninth's, with 200 ms of plain carrier before the first frame of each press, the stage and the line on and silent. One press sends four frames, and four more after 46 s with the radio still on; the fifth has the carrier first too. Five power-ons, the first frame 190 to 308 s after the last one before it (not known for the first). 38 of the 40 frames were read:

| First frame of a set | After a power-on | After 46 s, the radio on |
| --- | --- | --- |
| level in the chip as the carrier starts | 392 to 496 | 240, all 5 |
| in the silence, 100 ms on | 168 to 184 | 176, all 5 |
| **as the frame starts** (an ordinary frame: 680 to 688) | **680 to 688, all 5** | 680 to 688, all 5 |
| read, of those the receiver could hear | 3 of 3 | 5 of 5 |
| carrier against the frames after it | -244 to -387 Hz | -224 to -305 Hz |

Round by round (carrier against the frames after it in Hz; levels as the carrier starts / in the silence / as the frame starts / 40 ms on):

| | 1 | 2 | 3 | 4 | 5 |
| --- | --- | --- | --- | --- | --- |
| frame 1, after a power-on | -244 | not read | -387 | -367 | not read |
| its levels | 392 / 168 / 680 / 680 | 496 / 176 / 688 / 688 | 488 / 184 / 688 / 688 | 496 / 184 / 688 / 688 | 448 / 184 / 688 / 688 |
| frame 5, after 46 s | -224 | -224 | -285 | -305 | -244 |
| its levels | 240 / 176 / 680 / 680 | 240 / 176 / 688 / 688 | 240 / 176 / 688 / 688 | 240 / 176 / 688 / 688 | 240 / 176 / 688 / 688 |
| frame 3, ordinary: as it starts / 40 ms on | 680 / 688 | 680 / 688 | 688 / 688 | 688 / 688 | 688 / 688 |
| frame 7, ordinary | 680 / 688 | 680 / 688 | 680 / 688 | 680 / 688 | 680 / 688 |

Frames 2, 4, 6 and 8 weren't measured: they carry the others' numbers.

  - **Two things are wrong, both in the audio before the chip** (as the eleventh build shows; until then this said one): the line's jolt, and the stage's slow start after a rest.
    - The big one (4856) is solved by the line on before the key-up, in the everyday code. What is left after a power-on (856 to 1216) is most likely the stage's, and goes with the carrier first, in this test build only.
    - **The low carrier here is what the carrier first does by itself** (measured without a rest in the eleventh build: -259 Hz). Before that it was worked out: the fifth build had the control: the stage and the line kept on, no rest, a frame every 2 s. With 100 ms of carrier first the receiver read 1892 Hz (21 frames), without it 2097 (22): 205 lower, give or take 11. The chip's filter takes some 80 ms to hide a small steady offset in the audio, so a frame that starts at once reads high, and one after some carrier reads where the carrier settles. For 200 ms that comes to about 260. Read here: 256 lower after 46 s, give or take 17; 333 after a power-on, give or take 45.
    - After 46 s with the line on only at the first bit, the carrier was low as well (the eighth build). That one is the line's doing. The line on early takes it away, and what is left is the stage's, some 0.12 kHz high.
  - **The carrier first isn't in the everyday code.** After 46 s it does take the rest's effect away (the eleventh build), at the price of 0.2 s on the air and a frame 0.26 kHz below the others. The stage on earlier does it without either, but only after so short a rest: after 5 minutes and more it does nothing, and the carrier first does most of it (the thirteenth). A second receiver reads frames with it much better too (below it). So this is open again.
  - **What was left in the level is gone by the time the frame starts:** 680 to 688 in all 5, against 856 to 1216 in all 8 of the ninth build. 200 ms are enough, and 100 ms may be. That a level like the ninth build's does harm isn't shown: its lost frames had no higher one than those read.
  - **The reads don't show that the carrier first helps:** 3 of 3 against 4 of 6 is easily chance (p = 0.4). After 46 s the frames of the eighth build were read without it too.
  - **The two not read don't count.** Both began as the receiver's window ended: one 44 ms before, too late for certain; the other about 78 ms before, most likely too late (a header takes 80).
  - **The frame with the carrier first reads 0.2 to 0.4 kHz lower, every time,** and the next one, 2 s later, never does (30 others: 2014 to 2136 Hz as the receiver reads it, in steps of 61). No harm to this receiver. For a narrow mode what counts is that all its frames start the same way, and that a frame started at once slides by some 0.3 kHz in its first 0.2 to 0.3 s.
  - These frames are the only ones after a rest and the only ones with the carrier first, so this build alone can't tell the two apart.
  - **Not the receiver starting its round anew:** in the ninth and tenth builds five ordinary frames were the first it heard after that, and all read as always.
  - **Nothing found in the firmware that changes after such a time:** on the sonde screen the chip doesn't sleep and its automatic frequency correction is off, and the processor's clock drops after 1 to 3 s.
  - No half of the DAC's buffer was filled late in any frame measured (counted here for the first time).

Eleventh build (Dec 25, 2026): 75 frames in 29 minutes from one press, each kind followed by an ordinary frame 2 s later. 74 were read. "The stage" is PB8 and "the line" DAC1 through PC12. The carrier is against the ordinary frames on either side, as the receiver reads it once, at the preamble, in steps of 61 Hz; one reading is good to some 35 Hz:

| Frame | Read | Carrier, Hz | Level as it starts (ordinary: 680 to 696) |
| --- | --- | --- | --- |
| **the everyday key-up, stage and line on 150 ms before** | | | |
| after 46 s | 4 of 4 | **+122** (183, 122, 122, 61) | 736 to 768 |
| after 5 minutes | 1 of 1 | **+305** | 1120 |
| after 9 minutes | 1 of 1 | **+427** | 1336 |
| the first one, 3 minutes after the radio was switched on | **0 of 1** | not known | 944 |
| **after 46 s, something changed** | | | |
| stage kept on, line on 150 ms before | 2 of 2 | +30, -30 | 784, 800 |
| stage and line kept on | 2 of 2 | 0, 0 | 792, 792 |
| stage and line on 2 s before | 2 of 2 | +30, 0 | 752, 760 |
| line kept on, stage on 150 ms before | 2 of 2 | +122, +92 | 712, 712 |
| stage on 150 ms before, line only with the first bit (before the cure) | 2 of 2 | -244, -122 | 600, 640 |
| 0.2 s of carrier first | 2 of 2 | -183, -305 | 688, 688 |
| **2 s after another frame** | | | |
| 0.2 s of carrier first | 4 of 4 | -259, give or take 26 | 680 to 696 |
| 2 s of carrier first | 3 of 3 | -305, give or take 18 | 688 to 696 |
| the same 0.2 s, REG_40 at 0.595 of the deviation, against that without the carrier first | 5 of 5 | -171 | 1040 to 1048 |
| filter 4 (REG_7E) | 4 of 4 | -137, give or take 9 | 680 to 688 |

  - **After a rest there are two faults, and they pull opposite ways.** Both are in the audio, neither in the frequency generator.
    - **The line on late** makes the frame start low. 150 ms before the key-up is enough for it. That is the cure already built in.
    - **The stage off for a long time** makes it start high, and 150 ms is too short. The cure for the line didn't cause this: it was there before, hidden by the larger low error.
  - **It is the stage, for 46 s of rest.** With the stage off through it (6 frames) the carrier is 117 Hz high, with the stage on through it or 2 s before (6 frames) 5 Hz: 112 apart, give or take 19 (p = 0.002, by shuffling). So the radio's or the receiver's temperature isn't it, nor the receiver starting its round anew: those frames rested as long.
  - **It grows with the rest.** The ninth build's four frames fall in the same line. Its shape can't be told from so few: a square root, a logarithm or a slow levelling off all fit. The next frame, 2 s later, is right every time, after 9 minutes too.
  - **The level doesn't tell how far off a frame is.** Stage kept on: some 790 with the carrier right. Line kept on: 712 with it 0.1 kHz off.
  - **A carrier first lowers a frame by itself,** rest or no rest, and by as much less as the deviation is less (0.66, give or take 0.08; 0.6 says the audio, 1 the frequency). So an ordinary frame starts some 0.28 kHz above where the carrier settles, and slides down as the chip's filter hides a steady offset in the audio. After 46 s it takes the rest's effect away too.
  - **The first frame after the radio was switched on came damaged,** its header found. The receiver had started listening only some 90 ms before, so its share can't be ruled out. The offset alone doesn't explain it: +427 Hz was read. All builds with the cure: 4 of 7 such frames read, and 6 of 6 after a rest with the radio on.
  - **What it was expected to show, and didn't:** the everyday key-up right after any rest.
  - **Not tried:** the stage kept on, or on 2 s before, after 5 or 9 minutes or a power-on; anything between 150 ms and 2 s after a rest; the PA on. "Kept on" was 44 of the 46 s, by the code; the frames report the line's time, not the stage's. By the code too, the chip's receiver was playing into the stage meanwhile, as it would on the sonde screen.
  - **What follows for the everyday code (not done, and dropped: after 5 minutes it isn't enough, the twelfth and thirteenth builds):** keep the stage on while the sonde screen is open, and the line's 150 ms as they are. Then no frame needs a longer wait after 46 s. The speaker should stay silent, for its own amplifier (PE4) stays off, and the radio's microphone is cut off meanwhile, so the stage has to go off before a voice key-up. The current it draws and what it does to receiving aren't known. On the RM-08 PB8 is the speaker's own amplifier, so that radio needs its own look.

Twelfth build (Dec 29, 2026): one press, 78 frames planned in 30 minutes. In two parts: 34 frames out of the chip's own generator, each followed by an ordinary one, and then the long rests with the stage on. Stopped by hand after no. 76, with only a generator frame and an ordinary one left. 9 of the 76 were read.

| Frame | Read | Carrier, Hz | Level as it starts / 40 ms on (ordinary: 688 / 696) |
| --- | --- | --- | --- |
| the first after PTT, the stage on for 3 s, the radio on for some 87 s | 0 of 1, damaged | not known | 1040 / 1040 |
| out of the generator, 15 kinds | **0 of 34** | | |
| ordinary, 2 s after one of those | **3 of 34** | **-1221, -1221, -916** | 1608 / 1608, measured once |
| ordinary, 2 s after another ordinary one or one after a rest | 3 of 3 | 0, 0, -61 | 688 / 696 |
| after 5 minutes, the stage kept on, line on 150 ms before | 1 of 1 | **+183** | 1072 / 752 |
| after 5 minutes, the stage on for the last 3 s, line as always | 1 of 1 | **+183** | 1064 / 752 |
| after 9 minutes, the stage kept on, line as always | 0 of 1, the receiver deaf | not known | 1224 / 768 |

  - **The stage is not all of it after 5 minutes.** With it on the frame is 183 Hz high, against 305 without (the eleventh build, another day), one frame each. Kept on through the rest or on for its last 3 s makes no difference. After 46 s the stage was enough (0 to 30 Hz). The first of the two came after a frame the generator had upset, the second after an ordinary one.
  - **The level at the start still grows with the rest, stage or not:** some 1070 after 5 minutes and 1224 after 9, against 1120 and 1336 without the stage. 40 ms on it is nearly as always. So something else has to settle: the line's side, on for its 150 ms only, or the chip's own microphone input. The thirteenth build says it isn't the line's time on.
  - **The 9 minutes were lost by the timing of the run, not by the radio.** The receiver listens for a second in rounds of 1236.07 ms, not the 1236.7 the run was made for, so 437 rounds later it was in the gap. It has two paces, some 1236.1 to 1236.7 ms and 1243.1 to 1243.5, one or the other from each start.
  - **The generator is no way out, as tried here.** Nothing was read, nor of the kinds made for one half or twice as strong or pushing the carrier down. The three whose timing was told were sent as meant: 86 us a write, at most 89, no bit over 0.1 us late, the quarter turn 10.0 ms. Whether anything like the two levels left the chip isn't known: only a receiver that shows the signal can tell.
  - **It also upsets the next ordinary frame, 2 s later:** some 1 kHz low, 2.3 times as loud all through, and mostly not read. Every register the generator changed was put back. One lead, not tried: the chip's automatic microphone gain (REG_19 bit 15) is on while receiving and only switched off for a key-up, so a frame may go out at whatever gain it had come to.

Thirteenth build (Dec 29, 2026): one press, 20 frames in 38 minutes, the radio on for 13 minutes before. All 20 were read. One frame of each kind after a rest; the offsets are against the ordinary frame 2 s later, good to some 35 Hz.

| Frame | Read | Carrier, Hz | Level as it starts / 40 ms on (ordinary: 697 / 697) |
| --- | --- | --- | --- |
| the first after PTT, stage and line on for 3 s | 1 of 1 | +549 | 1096 / 784 |
| ordinary, 2 s after another | 10 of 10 | 0, give or take 11 | 697 / 697 |
| after 5 minutes, as every day (both on 150 ms before) | 1 of 1 | **+244** | 1144 / 776 |
| after 5 minutes, both on for the last second | 1 of 1 | **+244** | 984 / 760 |
| after 5 minutes, both on for the last 3 s | 1 of 1 | **+305** | 1104 / 1104 |
| after 9 minutes, both on for the last 3 s | 1 of 1 | **+427** | 984 / 984 |
| 0.2 s of carrier first, 2 s after another | 3 of 3 | -264, give or take 10 | 696 / 696 |
| 0.2 s of carrier first, after 5 minutes | 1 of 1 | -367 | 688 / 696 |
| 0.2 s of carrier first, after 9 minutes | 1 of 1 | -427 | 696 / 696 |

  - **Getting the stage and the line ready earlier doesn't help after 5 minutes or more.** On for 0.15, 1 or 3 s the frame is as far off, and as far as in the eleventh build (+305 after 5 minutes, +427 after 9). So the stage explains the 0.1 kHz after 46 s, and most of what comes with a longer rest is something else.
  - **That something settles with the carrier on, not before.** After 0.2 s of carrier the level is an ordinary frame's, whatever the rest; without it, it starts 1.4 to 1.6 times as high, however long the stage and the line were on. That points into the chip, to its transmit audio. It isn't shown: which part, and why a rest matters to it, isn't known. Not tried: the microphone's automatic gain (REG_19 bit 15) off while resting.
  - **With the carrier first a rest moves a frame much less, but still moves it.** Against the same frame without a rest: 103 Hz lower after 5 minutes and 163 after 9, give or take 40; by the receiver's readings alone, without the frame beside it, 123 and 61. An ordinary frame moves by 244 to 427. One frame each.
  - **What follows:** the stage kept on while the sonde screen is open (the eleventh build's idea) isn't worth its price: it cures the smallest part. The carrier first is the best there is so far.

**A second receiver: a UV-K5** (its own firmware, RS41 through the BK4819's modem; Dec 29, 2026, by that project's notes). It heard the first eight frames of the thirteenth build's order, run over and over, side by side with the sonde receiver. Counted are the frames that one read. "Whole" is the serial and the position, both with a good CRC, before any repair; three tunings, 402.5000 to 402.5015 MHz, together.

| Frame | Whole | Whole after Reed-Solomon |
| --- | --- | --- |
| 0.2 s of carrier first | 37 of 55 | 47 of 55 |
| ordinary, 2 s after another | 24 of 72 | 37 of 72 |

  - **So a frame started at once is harder for some receivers, though the sonde receiver reads them.** It was better with the carrier first at each of the three tunings. Tuned 0.5 kHz higher it did better with the ordinary ones, which fits a carrier that starts high and slides down.
  - Not shown: whose fault it is. That receiver itself needs some 75 ms before its bits are good. Frames the sonde receiver missed aren't in the counts.
  - **0.2 s doesn't simply go back in:** with the 150 ms before the key-up and the 100 ms of the unkey, a frame would take more than its second.

**How much carrier that receiver needs** (Dec 29, 2026; the study its notes suggest). A test image worked from a computer, Dry TX, 40 frames 2.15 s apart in four runs, the kinds mixed at random; each frame timed to a moment when the sonde receiver listens. The stage and the line were kept on, but for the everyday kind, where they come on 150 ms before the carrier. The UV-K5, on 402.5000 MHz, logs the bits it captures; they were compared with the frame sent.

| Carrier first | Sonde receiver | Its error, median | UV-K5 captured | From how early, median (the preamble is 67 ms) |
| --- | --- | --- | --- | --- |
| none, as every day | 6 of 6 | 2350 Hz | 1 of 6 | 51 ms in |
| none, stage and line kept on | 7 of 7 | 2319 Hz | 2 of 7 | 45 ms in |
| 50 ms | 7 of 7 | 2258 Hz | 7 of 7 | 34 ms in, 20 to 60 |
| 75 ms | 7 of 7 | 2136 Hz | 7 of 7 | 5 ms in, but twice 25 to 32 |
| 100 ms | 7 of 7 | 2075 Hz | 7 of 7 | 5 ms in, every time |
| 200 ms | 6 of 6 | 2014 Hz | 6 of 6 | 5 ms in, every time |

  - **Without carrier first it captured 3 of 13, with 50 ms or more 27 of 27.** It mostly starts 70 to 110 ms after the carrier does, when the preamble, 67 ms long, is over. 100 ms is the least that let it start at once every time. More brought nothing.
  - **Keeping the stage and the line on makes no difference here:** the carrier's own start counts.
  - **What it captured was clean:** 28 of the 30 have not one wrong bit. The other two broke down on the way, after 50 and 200 ms of carrier; the sonde receiver read both frames. But 18 of the 28 lack bits, one to nine and once 40, with any length of carrier, and a frame with a bit missing can't be repaired as it stands: only 10 of the 30 could be read. Its notes say its modem drops bits.
  - Not shown: whether those 70 to 110 ms are its own (its gain, its DC filter) or this radio's carrier, which slides down by some 0.3 kHz in the first 0.2 s.
  - The sonde receiver restarts its receiver every 1.2 s and is deaf for part of that until it has heard a frame. So a first frame it misses proves nothing unless it was timed: it also missed the first in 5 of 17 runs sent by the UV-K5.

**The first frame after 50 s of rest** (the same day, the same set-up; the stage and the line on 150 ms before the carrier, as every day; ten rests, each followed by an ordinary frame with 100 ms of carrier 2 s later). Every frame was timed to a moment when the sonde receiver listens, and both receivers got all 20:

| Carrier first | Sonde receiver | Its error | UV-K5 captured | From | Level at the start, then |
| --- | --- | --- | --- | --- | --- |
| none, as every day | 4 of 4 | 2319 to 2380 Hz | 4 of 4 | 55 to 63 ms in | 270, 750 to 757 |
| 100 ms | 3 of 3 | 2075 Hz | 3 of 3 | 5 ms in, one from before the frame | 175, 700 |
| 200 ms | 3 of 3 | 2014 Hz | 3 of 3 | 5 ms in | 171, 698 |
| 100 ms, 2 s after another | 10 of 10 | 2075 to 2197 Hz | 10 of 10 | 5 ms in | 173, 700 |

  - **After 50 s the first frame is as good as any other.** Without carrier first it still starts louder than one 2 s after another, and up to 60 Hz higher. With 100 ms of carrier nothing of the rest is left to see.
  - The UV-K5 captured the ones without carrier 4 times of 4 after a rest, but 3 of 13 when they came 2 s after another, and none of 5 some 10 s after another (below). So it isn't the time since the last frame. What sets the 4 apart is their louder start; whether that helped it isn't known. Few frames.
  - Not tried in this way: minutes of rest, where the eleventh and thirteenth builds had the frame 0.2 to 0.4 kHz off without carrier.

**The first frame after a restart** (the same day). The radio was restarted ten times over the cable, and 7.4 to 7.9 s after each it sent one frame, the two kinds mixed at random, timed to a moment when the sonde receiver listens:

| Carrier first | Sonde receiver | Its error | UV-K5 captured | Level at the start, then |
| --- | --- | --- | --- | --- |
| none, as every day | 5 of 5 | 2319 to 2380 Hz | 0 of 5 | 182 to 185, 705 to 707 |
| 100 ms | 5 of 5 | 2136 to 2197 Hz | 4 of 5 | 172 to 176, 698 to 702 |

  - **None was lost, and none started off:** level and frequency are an ordinary frame's.
  - The one with 100 ms that the UV-K5 missed came just after it had captured noise, which ended 0.1 s before the carrier. Most likely that is why.
  - **This is not a power-on.** A restart over the cable is a reset of the processor, and the supply stays on. After real power-ons 4 of 7 such frames were read (above), some lost with the receiver listening. That is still open.

**What the three tests say together** (Dec 29, 2026): with every frame timed to when it listens, the sonde receiver read all 70, 22 of them without carrier first. The UV-K5 captured 7 of 22 without carrier and all but one of 48 with 50 ms or more. So a frame now has 100 ms of plain carrier first (`TxConfig::lead_ms`), for receivers like it; the DAC adds the 10 to 36 ms it takes to start after the key-up.

  - **It just doesn't fit in a second:** ten frames asked for exactly 1 s apart went out 1.007 s apart on the average, 0.999 to 1.015, none refused (the test image). More carrier would need the stage and the line kept on between the frames of one press.
  - What was measured there is a test image, with the same 100 ms.

**Another way round the audio line** (tried in the twelfth build, where nothing was read): the chip's own tone generator held at a steady level, the transmit filters off, and the frequency stepped by REG_40. Hiram sends FT8 and WSPR that way, with the sub-tone generator. Neither the stage nor the line is in that path.
  - Ferrite's bench has the idea too (`synthfsk`), noted as "no modulation" and too slow. By its timing then, a register write of some 270 us, its tone was stopped near half a turn, where the level is next to nothing, and not at a quarter. A write now takes some 75 to 100 us, and a bit of a radiosonde's frame 208.
  - Not known: whether the swing is enough (5.2 kHz worked out, 4.8 needed), and whether one or two steps a bit are clean enough.

- **A key-up has its own slot number** (`TX_SLOT`), so no slot's tone, bandwidth or receive-only setting is used. The Radio task checks the frequency again by itself.
- **What a frame says:** the callsign without its SSID, a running number, the time when the radio knows it, and the position when switched on. The sensors, the battery and the calibration are made up and always the same; the calibration's frequency field is 0.

| Where | What |
| --- | --- |
| `ferrite-core/src/sonde.rs` | `tx_check`, the bands; `may_send`, the Radio task's question before a key-up; `Send`, what a frame says; the frame built from it |
| `ferrite-app/src/sonde_tx.rs` | PTT, one frame a second, what stops it, the reasons it can't |
| `ferrite-app/src/screens/sonde.rs` | the Send page |
| `firmware/src/tasks/dsp.rs` | `play_sonde`, beside `play_sstv` and started the same way |
| `firmware/src/tasks/sonde.rs`, `radio/tx.rs` | the App's frames to the DSP task; the key-up |
| `ferrite-core/src/path.rs`, `txseq.rs`, `ferrite-radio/src/run.rs` | the audio stage and line ready before a key-up, for any mode that asks |
| `firmware/src/hal/audio.rs` | the audio line made ready, taken over by the playback, and off again |

- Green: `serials_from_callsigns`, `places_to_earth_axes`, `movement_there_and_back`, `fuzz_rs41_serial`.

| Test | In | Checks |
| --- | --- | --- |
| `sonde_tx_bands` | `ferrite-core` | every region. Extend TX off: 432.5 MHz allowed, 420.5 only where 70 cm starts at 420, 403.5 and 28.4 refused. On: 400.0, 403.5 and 405.97 allowed too, and still nothing else (399.99, 410, 162.55 and 28.4 refused) |
| `sonde_tx_never_on_distress` | `ferrite-app` | 405.975 to 406.125 MHz refused with Extend TX on, however often PTT is pressed |
| `sonde_tx_uses_the_slots_power` | `ferrite-app` | Low, Mid and High each reach `RadioCmd::TransmitData` as set, on 70 cm and in 400 to 406 MHz; a change while a frame is out applies to the next |
| `sonde_tx_needs_a_callsign` | `ferrite-app` | no callsign, or one that doesn't fit: refused, with the reason on the screen |
| `sonde_tx_only_on_ptt` | `ferrite-app` | nothing keys by itself; release, BACK and the timeout each stop it and unkey |
| `sonde_tx_position_is_opt_in` | `ferrite-app` | off by default, and then the frame's position is all zero; a phone's only when it is to be sent |
| `sonde_tx_within_the_voice_rules`, `a_frame_of_ours` | `ferrite-core` | nothing allowed that voice isn't; a frame read back by the receiver |
| `the_stage_ready_before_the_key_up`, `stage_first_is_for_data`, `the_stage_ready_on_the_pins`, `random_sequences_keep_the_rules` | `ferrite-core`, `ferrite-radio` | the stage and the audio line on together for their whole time before anything transmits, the stage off again after a failed key-up, never for voice; a key-up that doesn't ask leaves the line alone |
| `a_frame_after_100_ms_of_carrier` | `ferrite-core` | the samples start with 100 ms of nothing, then the preamble; the wait, a frame and the unkey leave 50 ms of a second |
| `the_audio_line_is_ready_and_off_again` | `ferrite-checks` | the sonde's key-up asks for the stage and the line; every unkey switches off a line that no playback took over, and never one that a playback has |
| `dummy_readings` | `urs41` | 51 frames give the whole made-up calibration, its check right, and 21.0 °C from its pieces 3 to 7 on, 1000 hPa from piece 42 and 45 % from piece 46 |
| `humidity_and_pressure`, `humidity_and_pressure_need_their_own_pieces`, `no_humidity_or_pressure_from_nonsense` | `urs41` | both against the model, on the way up; only their own pieces are needed; broken sensors and calibrations give nothing |
| `its_own_mathematics` | `urs41` | `exp`, the vapour's ratio and the standard atmosphere, against the standard library and the published table |
| `sonde_tx_needs_extend_tx_there`, `sonde_tx_page` | `ferrite-app` | what the page says, and that all of it fits |
| `sonde_tx_the_radio_says_no`, `sonde_tx_waits_its_turn`, `sonde_tx_other_ptts` | `ferrite-app` | a refusal or an unkey by the Radio task, a task that never answers, an APRS frame under way, a remote's PTT, a receive-only build |
| `fuzz_sonde_tx` | `ferrite-app` | PTT, keys, settings and a radio that refuses, in any order: off the air within seconds of PTT up |
| `sonde_sending`, `sondes_match_their_goldens` | `sim/tests` | through the menus; the Send page's pictures on the three layouts |

Checked (Dec 23, 2026): the whole host suite with `sonde` on the RT-950 Pro (3,145 tests), the RM-08 (3,187) and Ferrite XL (3,141), and without it (3,110); lints; the image checks. The UI tests on the RT-950 Pro's and the RM-08's simulators ran before the last changes to the signal and the made-up sensors, which touch no screen. 18 deliberate mistakes in the sending rules (no distress check, no timeout, PTT's release ignored, the position always sent and so on) were each caught.

### 6. Temperatures (done)

`calib.rs`. Green: the calibration and temperature tests, `fuzz_rs41_calibration`. Everything in the crate passes now, so it is in the workspace's `default-members`: `just test` and `just lint` cover it.

### 7. Humidity and pressure (done)

`Calib::humidity`, `Calib::pressure`; two more rows on a sonde's page, and `temp=`, `humidity=` and `pressure=` in the text state.

- **Pressure** is a polynomial of the sensor's count and its temperature. Only an RS41-SGP has the sensor, and the newest sondes' short measurements (0x7F) leave it out. It needs pieces 33, 34 and 37 to 42 of the calibration: 10 to 51 frames.
- **Humidity** is a polynomial of a capacitor's value and its temperature, less what thin air adds, and then taken from the sensor's temperature to the air's, since the sonde heats the sensor. It needs pieces 3 to 20 and 42 to 46: 30 to 51 frames, a second each, by where in its round the sonde is.
- **Thin air** needs a pressure: the sonde's own, else the standard atmosphere's at its height. With neither (no GPS fix and no sensor) there is no humidity.
- **No mathematics library:** the two places that need logarithms sum a slope instead (Simpson's rule), and there is one small `exp`.
- **RAM:** 336 bytes more of the calibration are kept (496), and 24 for the values: `Log` is 856 bytes.
- **One calibration is kept,** that of the sonde heard last. Another one heard in between (a scan, another frequency) makes it start again; the old temperature, humidity and pressure then go from the page until enough of it is back. One for each sonde in the list would take 2.5 KB more.
- **In large text** (the RM-08, Ferrite XL) humidity stands beside the temperature, or pressure wouldn't fit. The RM-08's page has no room left for the model of a sonde going up.

| Checked | |
| --- | --- |
| Against `tools/vectors.py`, in double precision and by the equations as written | seven heights to 33 km, with and without the pressure sensor: within 0.05 hPa and 0.03 % |
| Against another decoder's results | 20,000 random readings: the same temperature, pressure within 0.0003 hPa, humidity within 0.23 %. By the height alone within 1.9 %: its atmosphere is a plain exponential. With the differences found taken out, within 0.05 % |
| Deliberate mistakes | 19 of 19 caught |
| A real sonde's readings | Dec 30, 2026, an RS41-SGP at a window, with its own calibration: 11.1 °C, 65 % and 941.6 hPa at 745 m, where the standard atmosphere has 927. Not compared with another receiver's yet; the calibrations in the two checks above are made up |
| On the air | Dec 30, 2026, the everyday image on the RT-950 Pro, forty made-up packets of the usual kind from a UV-K5 at its lowest power: all forty read, by the sonde receiver too. In the last ten, from 120 m to 33.5 km, the two showed the same temperature and pressure to a tenth, those of the model, and the same humidity to the RT-950 Pro's whole percent. The first humidity came with the thirtieth packet, the last piece it needs |

### 8. Hunting a sonde (tried on the bench, not outside yet)

OK on a sonde's page hunts it, on two screens Ferrite has already: the dial of "Go to waypoint", which leads to the sonde's last place, and "Fox hunt", with the level on its frequency. OK (or ◀▶) goes from one to the other, BACK back to the sonde's page. The radio goes on reading its frames on both, so the dial follows it.

On the bench (Dec 30, 2026): a UV-K5 beside the RT-950 Pro sent ten frames, each from another place, while the cable gave the radio another place of its own each time. The dial was right in 21 of 21 readings, from 148 m to 1.3 km (below 1 km, the distances logged were within 1 m), and amber after 30 s of silence. A real GPS wasn't part of it.

Fox hunt there, the same two radios, ten packets with the UV-K5's transmitter switched off between some: the noise at -87 dBm, the UV-K5 at its lowest power at -73 and still; no dip in a sonde's silence of 0.48 s; down to the noise 1.1 to 1.4 s after the last carrier; green while packets came and white after; 2 cleared the peak, and ▲ kept it. The peak was -22 dBm all the same: the UV-K5 sends a burst of 15 ms or more at a higher power each time it keys up, and one reading of it is held like any other and stays as the peak. With that corrected in the UV-K5, none in ten key-ups the same day: -75 to -78 dBm, the noise at -87. A real sonde has no such burst, but other transmitters and interference do.

The first idea was one new screen with the arrow and the level together. Two known ones need no new layout on three radios, and each has the whole display for what it shows.

| | |
| --- | --- |
| Go to | the serial, how long ago the place came, the place, the dial with what "up" is under it, the distance, the bearing, and the sonde's height where a waypoint has the time to get there |
| Fox hunt | the serial, the peak, the level, the bar and the history, with the keys of MENU 0 4 7: ▲▼ the length, 1 starts again, 2 clears the peak |

- **What "up" is** the dial says as for a waypoint: "Course up" from 3 km/h, "North up" below. There is no compass, only the GPS's direction of travel. How far to turn, in words, was left out: the arrow shows it.
- **An old place is amber:** the arrow, the distance and the age, once the sonde has been silent for 30 s or its last frame gave no place. A sonde on the ground isn't heard far, so its last place is often from before it landed.
- **Without our own fix** the page says so in place of the distance. **A sonde without a place** opens Fox hunt at once, and its dial page says why there is none.
- **The level is held** for 0.75 to 1.5 s, because a sonde sends 0.6 s of every second. It is that of the frequency, not of the sonde: interference or another sonde raises it too. So it is green only while the sonde's own frames are read.
- **Hunting listens where the sonde was heard,** and ends a scan.
- **The sonde hunted keeps its row** (`Log::keep`): silent on the ground, it would be the first to go when a seventh is heard. The list still lasts only until power-off.
- **The last metres** are for the level and the eyes: the GPS's error is as large as the distance by then.
- **Ferrite XL's go-to page** cut off the end of the longitude, a waypoint's too. It writes minutes to two decimals now.

Text state: `page="go"`, `page="fox"`, the latter with Fox hunt's own line.

To settle outside, with a sonde or the UV-K5 at its lowest power put somewhere known: whether 3 km/h is right for someone on foot, who may walk little faster; whether the hold is right for sweeping an antenna.

### 9. The last ten seconds (done)

A row on a sonde's page, "Last 10 s": ten blocks, a second each, the newest on the right. `Sonde::last_ten`, `kv_blocks`; `last10="#####.x###"` in the text state. PR 836 has such a row too, with other blocks.

- **A whole green block** is a frame read, **the lower half in amber** one that came but couldn't be read, **an empty one** nothing. The shapes differ too, for night red and for who can't tell the colours.
- **A second counts as missed once its frame is half a second late.** Senders' clocks and ours differ, so a frame is put in the nearest second after the one before: a sonde sending every 0.993 or 1.007 s never shows a gap.
- **Whose an unreadable frame was can't be known.** It counts for the sonde heard last on that frequency, and noise taken for a frame counts too.
- **In large text** (the RM-08, Ferrite XL) the row stands in the place of "Heard" while anything came in the ten seconds, and "Heard" is back once they are empty. So the packet's number shows there only then.
- **RAM:** 48 bytes, `Log` is 904.
- **On the RT-950 Pro** (Dec 30, 2026), the everyday image, twice ten packets from a UV-K5 at its lowest power, with pauses and five of them spoiled past repair: the fifteen good ones read, the five spoiled ones amber, the pauses empty for as many seconds as they were long, and the row empty 11 s after the last packet. The second time it was compared with when the sonde receiver heard them: the same, second by second.

### 10. Scanning for sondes (done, and run on a radio)

Finds the sondes sending in 400 to 406 MHz without being told a frequency: the band scope's way of measuring shows where something is, and the decoder says whether it is an RS41. Listening on every 10 kHz step for a packet would take over ten minutes.

1. **Sweep** the band several times, and keep the strongest reading of each point. In steps of 10 kHz, 601 points, and in four parts (see what was measured).
2. **Pick the peaks** that stand out from the noise around them.
3. **Listen** there for 2 to 3 s. A packet read puts the sonde in the list; without one that frequency is left out for a while.

**Measured on the RT-950 Pro** (Dec 30, 2026; a test image, a UV-K5 at its lowest power, ten packets a set):

| | |
| --- | --- |
| The level after a move | drops to nothing, climbs, and jumps to its true value after 2.0 ms. Read at 2 ms it was some 13 dB short; from there on it stays |
| A point | the wait and 0.5 ms, by the band scope at 10 ms a point |
| With the sonde decoder running | 8 ms a point whatever the wait: it runs before the radio's own task and has nearly all the time. So the scan has to switch it off |
| How wide a sonde is | 2 to 4 dB less at 5 kHz from its centre, 12 at 7.5, gone at 10. Narrow receive is no better: 4 dB less noise, a narrower top |
| 25 kHz steps, the sonde halfway | **not seen at all.** On a point: 17.5 dB above the noise |
| The noise | -93 dBm on this desk, its highest point in a sweep about 7 dB above that. A steady carrier on 400.000 MHz, 11.5 dB above, with nothing sending |

- **10 kHz steps, on whole tens:** never more than 5 kHz off, which is enough to see a sonde but not to read it: 0 of 6 packets heard 5 kHz off could be corrected. So where two points beside each other stand out about as much, the scan listens halfway between them.
- **Two looks at each point, 0.4 to 0.6 s apart, are enough:** a sonde sends 0.6 s of every second, and its silence is too short to hide it from both. One look finds 60 %, and any number of them a whole second apart no more than that.
- **So four parts of some 150 points, each swept twice before the next:** with 3 ms at a point 4.4 s for the band (worked out from the above). Then 2 to 7 s for each peak: longer where packets come but can't be read.
- **A peak** is 6.5 dB or more above the middle of its part. The UV-K5 stood out by 7 to 12 dB, and by the least halfway between two points; the noise got to 6.
- **Tried from the computer before it was written,** on the test image: a script swept, picked the peaks and tuned to them, the UV-K5 on frequencies the script's looking part wasn't told. With peaks from 5 dB on it found all of 16, on the six frequencies of the test list each time to the kHz.
- **Reading is the weaker half here:** the sonde receiver, going through the same six frequencies, read the sonde on all six; the RT-950 Pro found all six and read it on one, for its sweeps took up to 7.7 s of the ten packets (a computer in between, the decoder on), and on 400.810 and 405.905 what came was too damaged, three packets in a row.
- **The UV-K5 doesn't fall silent between its packets:** its carrier was there in 70 of 70 moves to its frequency, at any moment of the second. So it can't show whether a sonde's silence hides it; the simulator has to, or packets sent one by one.
- **Weak sondes can be missed:** the decoder may read one that doesn't stand out in a sweep.
- **Strength doesn't say what it is.** Other kinds of sonde and interference are peaks too; only a packet read counts.
- **It can't sweep and decode at once** on the same chip, so a sonde being followed loses packets during a sweep.
- **PR 836 scans too,** 400.160 to 405.990 MHz.

**What was written:** `ferrite-core/src/sonde_sweep.rs` (where to tune, which points stand out), the Radio task's `sonde_sweep` and `sonde_point`, and `ferrite-app/src/sonde_scan.rs` (what to listen to, for how long, and when it ends).

- **SIDE2 on the list starts and stops it,** as on the ACARS list. The header says "400-406 scanning" in a sweep, and the frequency it listens on.
- **A round:** a sweep, then the peaks, the highest first. Every sonde read goes in the list. After a round that had any, it ends on the strongest. Otherwise it goes on until it is stopped, and then the screen is back on its own frequency.
- **A peak without a packet** (a steady carrier) is left out for a minute. One whose packets can't be read isn't: it is a sonde.
- **◀▶, a typed frequency, # and PTT end it** and have the screen's own frequency back first, so nothing is ever sent where the scan was.
- The three hints at the bottom are now OK, # and SIDE2: ◀▶ still changes the frequency.

To test, in this order:

1. **Measured on a radio before anything was written:** done, above. Still to be timed: a whole sweep of 10 kHz steps at 3 ms.
2. **In the simulator: done.** No sonde, one, several at once; one 5 kHz off a point; a steady carrier; one that can't be read; one that falls silent halfway; every key in a scan. 6,000 random sweeps at the UV-K5's strength missed one sonde, halfway between two points; 150 whole scans with random sondes all ended on one of them.
3. **The whole scanner on the air.** Each scan may need more than ten packets, as the UV-K5 has to send until it ends.
   - Found: a script sets the UV-K5 (`--freq`) to 400.810, 401.295, 402.500, 403.640, 404.085 and 405.905 MHz in random order and presses SIDE2. Whether it is found, how far off, and after how long. The sonde receiver scans the same six and says whether the packets were good.
   - **Done: 6 of 6,** on Dec 30, 2026: each ended on the exact frequency with the sonde in the list, after 5.3 to 15.6 s; no packet came damaged. The sonde receiver read all six too. A sweep takes 4.4 s on the radio, as worked out.
   - **What made the slow ones slow:** the sonde was always the first peak listened to and read at once, but the round goes on over the rest: the carrier on 400.000 and up to three points of noise between 401.3 and 402 MHz, 2.3 s each.
   - **A first run read nothing,** though it stopped on the right frequency all six times: the UV-K5 stood where it came in at -84 to -88 dBm, not -75.5 as before. There 0 of 40 packets on 402.500 could be read, with or without a scan before; moved back, 10 of 10. The sonde receiver's level, -94 dBm, was the same in both places. So a scan sees sondes some dB too weak to read.
   - Nothing sending: the list stays empty. **Done:** 26 s, 400.000 listened to once, one point of noise once, nothing in the list, and back on the frequency from before.
   - Weak: the UV-K5 further and further away until the scan misses it, then whether the decoder still reads it when told the frequency. That is the range the scan costs.
4. **A real sonde in flight,** on a day of a launch with the antenna on, against what SondeHub shows flying and where.

Not covered by the bench: two sondes at once on the air, with the UV-K5 the only sender (the simulator has that case).

### 11. Sondes on slot C (idea, nothing written yet)

Slot C listens for a sonde in the background, as it does for APRS and in Pager mode, while home and slots A and B are used. Today the receiver runs only with the sonde screen open. C's card on home shows the serial, height, distance and age, and the list fills by itself.

- **APRS, pagers or sondes, one at a time:** there is one decoder slot in memory, and all three would use slot C.
- **The UHF chip is taken all the time,** since any moment away can cost a packet. A or B on VHF has the other chip; on UHF it has to share. APRS has a setting for who wins a shared chip (0 5 9 7), and this needs one like it.
- **The audio of A and B must stay out of the decoder's.** How the two chips' audio is kept apart hasn't been looked at; it comes first.
- **The processor is the largest risk.** The sonde screen is about 56 % busy while a sonde is heard and 87 to 90 % while none is. A and B at work add to that, so it may have to search with fewer than three filters.
- **No key tone** while it listens, as on the sonde screen: more noticeable on home.
- **Sending on A or B** loses the packets of that time.
- **Battery Save** can't put that chip to sleep.

Start with a fixed frequency and a plain card. The scan (10) could set the frequency later.

To settle: whether the audio can be kept apart; who wins the UHF chip; where in the menu it is turned on; what happens to it in Low Power Mode, where APRS and Pager mode give slot C back.

To test: in the simulator, the change between APRS, Pager mode and this, and slot C as it was afterwards; A and B on VHF and on UHF; sending; Low Power Mode. On a radio, ten packets from the UV-K5 at its lowest power each time: on home alone, with a voice signal on VHF, with one on UHF, and with keys pressed, reading the processor's load and the packets lost.

## Cost

| | |
| --- | --- |
| RAM, receiver | 6.0 KB for the bank of three, in the decoder slot, whose budget is 13 KB: 2.8 KB more than its largest other decoder since 0.9.20 (about 50 bytes before, when SSTV's was bigger) |
| RAM, the rest | some 930 bytes: six sondes with the calibration of the one heard, a short queue. The frames wait in the SSTV picture's ring |
| RAM, sending | about 700 bytes: the frame going out and its modulator, in the DSP task. In a receive build too |
| CPU, receiver | On an RT-950 Pro at 120 MHz: 87% busy on the sonde screen, 34% on the home screen (Dec 29, 2026), so the bank of three takes some 53%. No sample came late, but little is left. One receiver alone, counted in a Cortex-M4 emulator on noise: 8.3 million instructions a second, 8.8 while reading a frame. Since then one filter listens alone once it has proved the best: 37% of the bank's work, timed on a PC, and on the radio the sonde screen is 56% busy while a sonde is heard (one count of 10 s, the same day). With none heard it is as before |
| CPU, sending | 3.3 million instructions a second at 48 kHz, counted the same way |
| CPU, correction | 0.25 million instructions for a good frame, 0.4 million with 24 wrong bytes (1.6 ms), counted the same way; 0.3 KB of stack |
| Flash | 30 KB in all, some 4 KB of it in the fast flash (Jan 1, 2027) |

What each build has left on Ferrite 0.9.20 (the fast flash Jan 1, 2027, everything here included): the stack to spare by `tools/stackcheck.py --nested`, and the fast flash used of its budget, 212 KB (`__fast_budget` in `firmware/memory.x`). `no-sat` leaves out satellite mode (MENU 0 3 6 is greyed, "not included"); it's a variant of `tools/mkbtf.sh` and `tools/mkbinx.sh`, as `sonde` is.

| Build | Stack, before | `sonde` | `sonde no-sat` | Fast flash, before | `sonde` | `sonde no-sat` |
| --- | --- | --- | --- | --- | --- | --- |
| RT-950 Pro, receive | 18,100 B | 13,768 B | | 162.0 KB | 165.6 KB | |
| RT-950 Pro, transmit | 17,276 B | 12,936 B | 14,576 B | 180.9 KB | 184.9 KB | 181.0 KB |
| RM-08, transmit | 11,228 B | 6,632 B | 8,272 B | 192.9 KB | 196.8 KB | 192.9 KB |
| Bench (`tx-bench`) | 12,652 B | 8,472 B | 10,112 B | 205.9 KB | 209.8 KB | 205.9 KB |

So no build is short of RAM for the sondes any more (before 0.9.20 the RM-08's transmit build and the bench build were), and the RM-08's transmit build has them with satellite mode too, with 15.2 KB of the fast budget left. The bench build has them with satellite mode too, with 2.2 KB left; it was 1.5 KB over until Jan 1, 2027. Bench steps 1 and 2 below use the bench build without `sonde`.

What runs once a frame is in the slow part of the flash, by name in `firmware/memory.x`: a frame corrected and read, its sensors and its place worked out, and one of ours built before it is sent. That gave 11 KB of the fast part back.

Since Jan 1, 2027 these are there too, another 3.6 KB; not yet run on a radio:

- **The Radio task's part,** once a tick or a point of the sweep, at a command or a key-up (`tasks/radio/sonde.rs`). The chip's writes it calls stay fast.
- **The modulator,** though it runs for every sample: some 70 instructions each, about 0.1 ms for a block that plays for 2.7, and no receiver runs meanwhile.

What stays fast, some 4.5 KB with what a build without `sonde` has of it:

- **The receivers, 2.1 KB.** With no sonde heard the processor is 89 to 93% busy, some 53 of it theirs: a fifth slower and audio is lost.
- **Bits of Ferrite's own functions, 1.4 KB:** whether the sonde screen has the chips, asked every tick; what may be sent; the audio line made ready, with interrupts off; the battery's read timed between two samples. Each is a few instructions, and a call would be as long.
- **Fragments that the compiler shares between functions, 0.7 KB,** which `memory.x` can't tell apart, and small helpers.

On an RT-950 Pro the first move, the 11 KB, costs no packets and no load that shows (Dec 30, 2026). Ten packets each from a UV-K5 beside it, to the image before the move and the one after; the damage was added on purpose, before the errors of the way over the air:

| Wrong bytes added in each half | Before, read | After, read |
| --- | --- | --- |
| 0 | 10 of 10 | 10 of 10 |
| 5 | 9 of 10 | 10 of 10 |
| 8 | 7 of 10 | 9 of 10 |
| 12, all that can be corrected | 0 of 10 | 0 of 10 |

One or two packets more or less are chance with ten. The sonde screen was 91% busy before and 89 to 93% after with nothing heard, and 94% and 93% at the most, all read over the cable, which adds to it.

Sending, from the same image in Dry TX: a sonde receiver decoded all 25 frames of one held PTT with the usual blocks, and all 25 of another with the newest sondes', 0.96 to 1.02 s apart, each with the right serial and position (Dec 30, 2026).

## Bench

In this order; the first two can stop the rest.

1. **The receive audio.** Known for two radios: see [the first try on a radio](#the-first-try-on-a-radio). A real sonde at a window was read too. Still to do: one in flight; a weak signal; the best level; a third radio.
2. **A sonde's signal into that same recording**, from a generator or a real sonde overhead, and through this crate's receiver on the PC.
3. Narrow against wide bandwidth, with the carrier 2 kHz off. The signal is about 10 kHz wide before that, so narrow may be too tight.
4. Sensitivity: the level for 9 frames in 10, beside ACARS's and APRS's figures.
5. Our signal, into a dummy load: deviation, bandwidth and shape with `tools/sdrtx.py`, on 70 cm and at 403.5 MHz, then a second radio. At 403.5 also the output at Low, Mid and High, against 432.5.
6. The same into a sonde receiver that isn't ours, at 403.5 MHz with Extend TX on. **First switch off its uploads** (SondeHub and APRS), or a test frame with a position goes on the public map as a sonde. Wanted: the callsign as the serial, the frame number going up by one a second, and with the position on, the right place.
7. Key-up: the cause found, and the audio stage now ready before it ([Sending from the radio](#5-sending-from-the-radio-a-sonde-receiver-reads-it)). Counted on the air that way too (79 of 79 at a frame a second). Then the first frame since power-on: the audio line is now ready before the key-up too. That frame was counted after real power-ons (the ninth and tenth builds). Then 100 ms of carrier before each frame, for receivers slower than the sonde receiver (Dec 29, 2026). Still to do: the stage after a long rest, where the first frame is 0.1 to 0.4 kHz high (the eleventh), and why some first frames after a power-on come damaged.

## Proposed manual rules

For a chapter 27c with the prefix `SONDE`. The tests don't cite these yet: `tools/testplan.py` fails on a rule the manual doesn't have. Add the numbers to the tests when the chapter goes in.

| Rule | Says | Tests |
| --- | --- | --- |
| SONDE-1 | MENU 0 4 9 opens the screen; it receives while open | `sondes`, `the_frequency` |
| SONDE-2 | Frames: 320 or 518 bytes, either polarity, up to 12 wrong bytes in each half corrected | `codec.rs`, `receiver.rs` |
| SONDE-3 | A block with a bad CRC is never shown | `a_bad_block_hides_only_itself` |
| SONDE-4 | No fix, encrypted and a position format not known are said as such, never as a place | `no_fix_no_position`, `newer_blocks`, `encrypted_sondes`, `where_it_is`, `sonde_screens` |
| SONDE-5 | Temperature, humidity and pressure appear when their calibration is here, never by another sonde's, and go when it starts again | `temperature_needs_its_own_pieces`, `humidity_and_pressure_need_their_own_pieces`, `another_sonde_starts_again`, `readings_go_with_their_calibration`, `old_weather_goes` |
| SONDE-6 | No signal makes it stop, reboot or miss the next good frame | `fuzz_*`, `receiver_recovers_*`, `sonde_clock` |
| SONDE-7 | Sending: amateur bands from 144 MHz; with Extend TX 400 to 406 MHz too, but never the distress frequencies | `sonde_tx_bands`, `sonde_tx_needs_extend_tx_there`, `sonde_tx_never_on_distress` |
| SONDE-8 | Sending: on PTT only, with the callsign as the serial, never one like a real sonde's | `serials_from_callsigns`, `sonde_tx_needs_a_callsign`, `sonde_tx_only_on_ptt` |
| SONDE-9 | Sending: position only when switched on | `sonde_tx_position_is_opt_in` |
| SONDE-10 | Sending: at the slot's power | `sonde_tx_uses_the_slots_power` |
| SONDE-11 | The newest sondes' blocks: place, movement and temperature as from the usual ones; sent when # on the Send page says so | `newer_blocks`, `telemetry_in_the_newer_blocks`, `dates`, `sonde_tx_newer_blocks` |
| SONDE-12 | A packet that can't be read takes nothing away: the last place stays, until a good one brings the next | `a_lost_packet_keeps_the_place` |

## Running the tests

The crate alone; `cargo test`, `just test` and `just lint` run these too:

```bash
cargo test -p urs41
```

The app and the simulator with the radiosondes in (`just test` builds them without):

```bash
cargo test --features ferrite-core/sonde,ferrite-app/sonde,ferrite-store/sonde,ferrite-sim/sonde
```

The simulator's window, with a sonde on 403.000 MHz:

```bash
cargo run -p ferrite-sim --features sonde -- --window
```

**Real frames and recordings** aren't in this repository (AGENTS.md). Three tests use them when the test data folder has an `rs41/`, and pass without checking anything when it doesn't:

```bash
git clone https://github.com/einergehtnochrein/ra-firmware
git clone https://github.com/bazjo/RS41_Decoding
mkdir -p ../testdata/rs41
python3 -I digimodes/urs41/tools/vectors.py --real ../testdata/rs41/real.hex ra-firmware/tests/src/test_rs41.cpp RS41_Decoding/RS41-SGM/example_raw_data/*.txt
cp RS41_Decoding/RS41-SGM/example_raw_data/RS41-SGM_N5140102.wav ../testdata/rs41/sgm-41.wav
```

The number at the end of a recording's name is how many good frames it must give.

The made-up sonde's vectors in `tests/vectors/` come from `python3 -I tools/vectors.py`.

## Sending this upstream

Ferrite takes issues, not pull requests (AGENTS.md). A mode of this size is worth an issue or a word on the Discord before phase 3, since the maintainers decide whether its flash is worth it.
