#!/usr/bin/env python3
"""The RS41 test vectors, from a model of the frame written apart from the crate (standard library only).

    python3 -I tools/vectors.py                       # rewrites tests/vectors/*.hex and prints the numbers the tests quote
    python3 -I tools/vectors.py --real OUT FILE...    # real frames, for the testdata folder (TESTDATA/rs41/*.hex)

The crate's encoder and this one share no code, so a mistake has to be made twice to pass. The model itself was checked
on real sondes (PLAN.md, "What was checked"). `--real` reads, as data only, the files PLAN.md names:

- ra-firmware's tests/src/test_rs41.cpp (BSD-3-Clause): one whole frame as its receiver hands it over, header left
  out, bits most significant first, still whitened.
- the RS41-SGM captures of bazjo/RS41_Decoding (*.txt): clear frames in hex, with or without spaces. That repository
  states no licence: keep its files, and what this makes of them, out of Ferrite's.
"""
import math
import pathlib
import re
import struct
import sys

HEADER = bytes.fromhex("8635F44093DF1A60")
MASK = bytes.fromhex(
    "96833E51B14908983205590EF944C6262160C2EA795D6DA15469470CDCE85CF1"
    "F776827F0799A22C937C3063F5102E61D0BCB4B606AAF423786E3BAEBF7B4CC1"
)
STANDARD, EXTENDED = 320, 518

# --- Reed-Solomon RS(255,231): GF(256) on 0x11D, roots 2^0 to 2^23, lowest degree first --------------------------------
EXP, LOG = [0] * 510, [0] * 256
_x = 1
for _i in range(255):
    EXP[_i] = EXP[_i + 255] = _x
    LOG[_x] = _i
    _x = _x << 1 ^ (0x11D if _x & 0x80 else 0)


def mul(a, b):
    return EXP[LOG[a] + LOG[b]] if a and b else 0


GEN = [1]
for _i in range(24):
    GEN = [a ^ b for a, b in zip([0] + GEN, [mul(c, EXP[_i]) for c in GEN] + [0])]


def parity(message):
    """The 24 check bytes, x^0 first; the message's first byte is x^24's coefficient."""
    r = [0] * 24 + list(message)
    for d in range(len(r) - 1, 23, -1):
        f = r[d]
        for j in range(25):
            r[d - 24 + j] ^= mul(f, GEN[j])
    return bytes(r[:24])


def codeword_ok(frame, k):
    cw = list(frame[8 + 24 * k : 32 + 24 * k]) + list(frame[56 + k :: 2])
    for i in range(24):
        acc = 0
        for c in reversed(cw):
            acc = mul(acc, EXP[i]) ^ c
        if acc:
            return False
    return True


# --- frames ------------------------------------------------------------------------------------------------------------
def crc16(data):
    c = 0xFFFF
    for b in data:
        c ^= b << 8
        for _ in range(8):
            c = (c << 1 ^ (0x1021 if c & 0x8000 else 0)) & 0xFFFF
    return c


def block(ident, data):
    return bytes([ident, len(data)]) + data + struct.pack("<H", crc16(data))


def frame(size, blocks):
    body = b"".join(blocks)
    left = size - 57 - len(body)
    body += block(0x76, bytes(left - 4))
    f = bytearray(HEADER + bytes(48) + bytes([0x0F if size == STANDARD else 0xF0]) + body)
    assert len(f) == size
    for k in (0, 1):
        f[8 + 24 * k : 32 + 24 * k] = parity(f[56 + k :: 2])
    assert codeword_ok(f, 0) and codeword_ok(f, 1)
    return bytes(f)


def whiten(f):
    return bytes(b ^ MASK[i % 64] for i, b in enumerate(f))


def blocks_of(f):
    p, out = 57, []
    while p + 4 <= len(f) and p + 4 + f[p + 1] <= len(f):
        d = f[p + 2 : p + 2 + f[p + 1]]
        out.append((f[p], d, crc16(d) == f[p + 2 + len(d)] | f[p + 3 + len(d)] << 8))
        p += 4 + len(d)
    return out


# --- WGS84 -------------------------------------------------------------------------------------------------------------
A, F = 6378137.0, 1 / 298.257223563
E2 = F * (2 - F)


def ecef(lat, lon, h):
    la, lo = math.radians(lat), math.radians(lon)
    n = A / math.sqrt(1 - E2 * math.sin(la) ** 2)
    return (n + h) * math.cos(la) * math.cos(lo), (n + h) * math.cos(la) * math.sin(lo), (n * (1 - E2) + h) * math.sin(la)


def ecef_velocity(lat, lon, east, north, up):
    la, lo = math.radians(lat), math.radians(lon)
    sa, ca, so, co = math.sin(la), math.cos(la), math.sin(lo), math.cos(lo)
    return (
        -so * east - sa * co * north + ca * co * up,
        co * east - sa * so * north + ca * so * up,
        ca * north + sa * up,
    )


def position(lat, lon, h, east, north, up, sats, sacc, pdop):
    r = [round(v * 100) for v in ecef(lat, lon, h)]
    v = [round(v * 100) for v in ecef_velocity(lat, lon, east, north, up)]
    return struct.pack("<iiihhhBBB", *r, *v, sats, sacc, pdop)


# --- the made-up sonde -------------------------------------------------------------------------------------------------
STATUS = struct.pack("<H8sBHHBbHHBBB", 1234, b"N0CALL  ", 29, 0, 0x0801, 0, 21, 0, 150, 3, 50, 33) + bytes(8) + b"FERRITE\0"
ADC = [170206, 132352, 191917, 556984, 489593, 557883, 166311, 132351, 191918, 329520, 287401, 414470]
MEAS = b"".join(struct.pack("<I", v)[:3] for v in ADC) + struct.pack("<HhH", 0, 2345, 0)
GPSINFO = struct.pack("<HI", 2400, 345678000) + bytes(v for i in range(12) for v in (i + 1, 0x70 + i))
GPSPOS = position(48.2, 16.37, 12345.0, 10.0, -5.0, 5.2, 9, 3, 17)
XDATA = b"0501036402CE1BD1B01E2A"
SONDE = [block(0x79, STATUS), block(0x7A, MEAS), block(0x7C, GPSINFO), block(0x7D, bytes(89)), block(0x7B, GPSPOS)]


# The calibration a sonde repeats, 16 bytes a frame: 51 pieces. Made-up trims on the nominal sensor curve.
# Humidity and pressure: numbers of a real sonde's size, every coefficient there is in use, none of them a real sonde's.
CAL = {"low": 750.0, "high": 1100.0, "taylor": (-243.9108, 0.187654, 8.2e-6), "t": 1.2625, "poly": (-0.25, 0.0125, 0.0, 0.0, 0.0, 0.0), "tu": 1.3125, "polyu": (0.125, -0.0125, 0.0, 0.0, 0.0, 0.0)}
CAPACITORS = (0.5, 47.0)
FILM = (45.0, 5.0)
FILM_MAP = [
    [-1.5, -2.0, 8.0, -3.0, 20.0, -30.0],
    [60.0, 35.0, 120.0, -90.0, 10.0, 15.0],
    [140.0, -120.0, -180.0, 90.0, 300.0, 250.0],
    [-200.0, 250.0, 150.0, -200.0, -260.0, -120.0],
    [180.0, -160.0, -90.0, 120.0, 80.0, 40.0],
    [-70.0, 40.0, 30.0, -50.0, -20.0, -10.0],
    [9.0, -6.0, 4.0, -8.0, 5.0, -3.0],
]
THIN_AIR = (0.35, -0.2, 0.15)
THIN_AIR_MAP = [[0.2, -0.15, 0.3, 0.1], [0.45, 0.1, -0.2, 0.05], [0.6, 0.08, 0.1, -0.05]]
PRESSURE = [[6.0, 60.0, 8.0, 0.9, 0.05, -0.002], [0.4, -0.15, 0.02, -0.003], [-0.004, 0.002, -0.0005, 0.00008], [0.00003, -0.00001, 0.000002]]
PRESSURE_SCALE = 1.2


def calibration():
    c = bytearray(816)
    struct.pack_into("<H", c, 0x002, round((403.5 - 400) * 100 * 64))  # reaches 410.24 MHz at most
    c[0x00D:0x015] = b"N0CALL  "
    struct.pack_into("<2f", c, 0x03D, CAL["low"], CAL["high"])
    struct.pack_into("<3f", c, 0x04D, *CAL["taylor"])
    struct.pack_into("<f", c, 0x059, CAL["t"])
    struct.pack_into("<6f", c, 0x05D, *CAL["poly"])
    struct.pack_into("<3f", c, 0x125, *CAL["taylor"])
    struct.pack_into("<f", c, 0x131, CAL["tu"])
    struct.pack_into("<6f", c, 0x135, *CAL["polyu"])
    struct.pack_into("<2f", c, 0x045, *CAPACITORS)
    struct.pack_into("<2f", c, 0x075, *FILM)
    struct.pack_into("<42f", c, 0x07D, *(v for row in FILM_MAP for v in row))
    struct.pack_into("<3f", c, 0x2A6, *THIN_AIR)
    struct.pack_into("<12f", c, 0x2BA, *(v for row in THIN_AIR_MAP for v in row))
    struct.pack_into("<18f", c, 0x25E, *PRESSURE[0], PRESSURE_SCALE, *PRESSURE[1], *PRESSURE[2], *PRESSURE[3])
    c[0x218:0x21F] = b"FERRITE"
    return bytes(c)


def temperature(now, low, high, trim, poly):
    """A platinum resistor between two reference resistors, then the sonde's own correction polynomial."""
    r = (CAL["low"] + (CAL["high"] - CAL["low"]) * (now - low) / (high - low)) * trim
    t = CAL["taylor"][0] + CAL["taylor"][1] * r + CAL["taylor"][2] * r * r
    return t + sum(p * t**i for i, p in enumerate(poly))


def vapour(c):
    """The pressure of water vapour that saturates air over water, Pa (Hyland and Wexler, 1983)."""
    k = c + 273.15
    return math.exp(-5800.2206 / k + 1.3914993 + 6.5459673 * math.log(k) - 0.048640239 * k + 4.1764768e-5 * k**2 - 1.4452093e-8 * k**3)


def atmosphere(m):
    """The standard atmosphere's pressure, hPa, to 47 km: its layers in closed form."""
    p, t, base = 1013.25, 288.15, 0.0
    for top, lapse in ((11e3, -0.0065), (20e3, 0.0), (32e3, 0.001), (47e3, 0.0028)):
        dz = min(m, top) - base
        warmer = t + lapse * dz
        p *= (warmer / t) ** (-0.0341632 / lapse) if lapse else math.exp(-0.0341632 * dz / t)
        if m <= top:
            return p
        t, base = warmer, top


def pressure(now, low, high, sensor_c):
    x = PRESSURE_SCALE * (high - low) / (now - low)
    return sum(c * x**i * sensor_c**j for j, row in enumerate(PRESSURE) for i, c in enumerate(row))


def humidity(counts, air, film, hpa):
    now, low, high = counts
    pf = CAPACITORS[0] + (CAPACITORS[1] - CAPACITORS[0]) * (now - low) / (high - low)
    wet = (pf / FILM[0] - 1) * FILM[1]
    warm, bar = (film - 20) / 180, hpa / 1000
    wet -= sum(b * warm**k * a * (bar / (1 + a * bar) - wet**i / (1 + a)) for i, (a, row) in enumerate(zip(THIN_AIR, THIN_AIR_MAP)) for k, b in enumerate(row))
    return sum(c * wet**j * warm**k for j, row in enumerate(FILM_MAP) for k, c in enumerate(row)) * vapour(film) / vapour(air)


# Counts a sonde could give on its way up: air, humidity, film, pressure, the pressure sensor's 1/100 C; and its height.
WAY_UP = [
    ([176000, 562500, 171200, 311200], 2345, 120),
    ([168000, 564500, 163900, 315100], 1800, 2500),
    ([160000, 563000, 156700, 322000], 900, 5600),
    ([148000, 560100, 146500, 340900], -650, 10300),
    ([138000, 556600, 140300, 382700], -1400, 15800),
    ([139000, 555700, 141500, 559700], -2100, 24000),
    ([143000, 555300, 145600, 1080500], -2550, 33500),
]


def weather():
    print("on the way up: counts, 1/100 C, height; then air C, film C, hPa by its sensor, % with that, % by its height")
    for (a, h, f, p), cc, m in WAY_UP:
        air = temperature(a, *ADC[1:3], CAL["t"], CAL["poly"])
        film = temperature(f, *ADC[7:9], CAL["tu"], CAL["polyu"])
        hpa = pressure(p, *ADC[10:12], cc / 100)
        wet = [humidity((h, *ADC[4:6]), air, film, q) for q in (hpa, atmosphere(m))]
        print(f"    ([{a}, {h}, {f}, {p}], {cc}, {m}, {air:.3f}, {hpa:.3f}, {wet[0]:.3f}, {wet[1]:.3f}),  # film {film:.2f}")


def write(name, note, f):
    out = pathlib.Path(__file__).resolve().parent.parent / "tests" / "vectors" / name
    out.write_text(f"# {note}\n# Made by tools/vectors.py; don't edit.\n{f.hex()}\n")


def made_up():
    std, ext = frame(STANDARD, SONDE), frame(EXTENDED, [*SONDE, block(0x7E, XDATA)])
    write("standard.hex", "A standard frame, clear (before whitening)", std)
    write("extended.hex", "An extended frame with one XDATA block, clear (before whitening)", ext)
    write("standard-air.hex", "standard.hex as sent, each byte least significant bit first", whiten(std))
    write("calibration.hex", "The 816 calibration bytes the made-up sonde repeats", calibration())
    print("air temperature:", round(temperature(*ADC[0:3], CAL["t"], CAL["poly"]), 4))
    print("humidity sensor's temperature:", round(temperature(*ADC[6:9], CAL["tu"], ()), 4))
    weather()
    print("position block:", struct.unpack("<iiihhhBBB", GPSPOS))
    print("places: lat 1e-7 deg, lon 1e-7 deg, height m, ECEF cm")
    for lat, lon, h in ((0, 0, 0), (48.2, 16.37, 12345), (-33.8688, 151.2093, 35000), (64.1466, -21.9426, 150), (-54.8, -68.3, 27000), (78.23, 15.4, 10), (0.0001, -179.9999, 1000)):
        print("   ", (round(lat * 1e7), round(lon * 1e7), h), [round(v * 100) for v in ecef(lat, lon, h)])


def real(out, files):
    lines = []
    for name in files:
        text = pathlib.Path(name).read_text()
        if "_rs41_raw_rx_frame[312] = {" in text:
            raw = re.findall(r"0x([0-9a-fA-F]{2})", text.split("_rs41_raw_rx_frame[312] = {")[1].split("};")[0])
            air = bytes(int(f"{int(h, 16):08b}"[::-1], 2) for h in raw)
            found = [HEADER + bytes(b ^ MASK[(i + 8) % 64] for i, b in enumerate(air))]
        else:
            run = re.sub(r"\s", "", text).lower()
            found = [bytes.fromhex(run[m.start() : m.start() + 640]) for m in re.finditer(HEADER.hex(), run) if len(run) - m.start() >= 640]
        good = [f for f in found if codeword_ok(f, 0) and codeword_ok(f, 1) and all(ok for *_, ok in blocks_of(f))]
        lines += [f"# {pathlib.Path(name).name}: {len(good)} of {len(found)} frames without an error"] + [f.hex() for f in good]
        print(lines[-1 - len(good)][2:])
    pathlib.Path(out).write_text("\n".join(lines) + "\n")


if __name__ == "__main__":
    if sys.argv[1:2] == ["--real"]:
        real(sys.argv[2], sys.argv[3:])
    else:
        made_up()
