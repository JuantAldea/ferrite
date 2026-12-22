# Changelog

## 0.1.0 (unreleased)

- Frames: whitening, CRCs, Reed-Solomon both ways, the blocks and their fields, positions to latitude and longitude, building a frame.
- The receiver: audio to frames, either polarity. A bank of them for a handheld's audio, which its coupling capacitors and the radio chip's low-pass smear: each behind its own filter, and the clearest reading is given. Once one has proved the best it listens alone, until it reads worse or nothing.
- The modulator: a frame to audio, Gaussian FSK at BT 0.5, after a wait for a transmitter that has to settle.
- Calibration from its 51 pieces, the model, the frequency, the air's and the humidity sensor's temperatures, relative humidity, and pressure from a sonde with a sensor for it.
- For frames of our own: a callsign as serial, a place and a movement to earth-fixed axes; made-up sensor readings with the calibration for them.
- The newest sondes' position block (0x82) and the short measurements (0x7F), read and written; their satellites (0x83) only written.
