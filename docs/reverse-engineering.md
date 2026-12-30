# How Macs Fan Control 1.5.23 drives the fans

Static analysis of the arm64 slice (SHA-256 `d40912cb…3452`) with REA/Ghidra and
`otool`, plus read-only SMC queries on a MacBookPro18,3 (M1 Pro). Nothing here was
observed by tracing the running app. Addresses are in the arm64 slice.

## Privilege split

- Reading `AppleSMC` needs no privileges; writing goes through a root helper,
  `com.crystalidea.macsfancontrol.smcwrite`.
- The helper is a thin XPC service with `open`, `close` and `write` commands. It
  validates the caller's code signature and lets one process own the session.
  All control policy lives in the app.

## SMC protocol

`IOConnectCallStructMethod`, selector 2, with the same 80-byte structure in and out:

| Offset | Field |
|---|---|
| 0 | key, FourCC as `u32` |
| 28 / 32 / 36 | data size / data type / attributes |
| 40 | result code (0 = success) |
| 42 | command: 5 read, 6 write, 8 key by index, 9 key info |
| 44 | index |
| 48 | 32 data bytes |

## Fan keys on MacBookPro18,3

| Key | Type | Meaning | Fan 0 | Fan 1 |
|---|---|---|---|---|
| `FNum` | `ui8 ` | fan count | 2 | |
| `F{n}Mn` | `flt ` | minimum RPM | 1200 | 1200 |
| `F{n}Mx` | `flt ` | maximum RPM | 5779 | 6241 |
| `F{n}Ac` | `flt ` | actual RPM, 0 when stopped | | |
| `F{n}Tg` | `flt ` | target RPM | | |
| `F{n}Md` | `ui8 ` | 0 automatic, 1 manual | | |

`Ftst` and the lowercase `F{n}md` do not exist on this model. The app supports a
second per-fan key format and an additional global key on other models; both key names
are built at run time and were not resolved because this model does not need them.

## Write sequence

- `applyFanProfileToSMC` (`0x10002b1d4`) sets every fan's mode, then writes the target
  RPM of fans with a fixed speed.
- `setFansControlModes` (`0x10004fe84`) writes one byte per fan and stops at the first
  failure.
- `setFanRPM` (`0x10004efc8`) writes a 4-byte float when the key is 4 bytes, or a
  big-endian 14.2 fixed-point value when it is 2 bytes (Intel).
- `updateFansControlModeToSMC` (`0x10002b908`) re-applies the whole profile at most
  every 3 seconds while the app is controlling speed.

## Temperature control

`SensorBasedControl_Simple::update` (`0x10003a988`), one sensor per fan:

- Works in whole degrees. Below the start temperature the target is the minimum RPM.
- Each degree is worth `(max - min) / (maxTemp - startTemp)` RPM.
- Keeps a tendency (increase, decrease, hold). While increasing, a falling temperature
  is ignored until more than 10 seconds have passed, then it holds; a further fall
  switches to decrease. After 60 seconds at an unchanged temperature it nudges the
  speed by half a step.
- Readings are valid only when `0 < t < 127` (`0x100051a04`).

## Sleep and wake

- Entering sleep (`0x10002e7c4`): apply the automatic profile. Models without a
  zero-RPM mode pin sensor-controlled fans to their minimum instead.
- After wake the active profile is applied again.
- `wakeSMCOnMacBookWorkaround` (`0x10002b574`) toggles all fans to manual for 500 ms
  and back, at most every 10 seconds. `updateThread` (`0x10002ddd8`) calls it only on
  certain models, with the automatic profile, for one specific power source. The value
  compared is 1; that this means battery is an inference from the function's purpose.

## Sensor keys used by this project

Present on MacBookPro18,3: `Tp01 05 0D 0H 0L 0P 0X 0b` (performance cores),
`Tp09 0T` (efficiency cores), `Tg05 0D` (GPU), `Tm00 04` (memory), `TB0T` (battery),
`TW0P` (wireless), `Ts0P` (trackpad), `TPMP` (power supply).

## Measured write behaviour (MacBookPro18,3, macOS 26.7.3)

- `F{n}Md = 1` followed by `F{n}Tg` works from root and needs no unlock key.
- From rest, 20% was reached in about 4 seconds. The fans settle within 40 RPM of
  the target.
- Writing `F{n}Md = 0` clears `F{n}Tg`, and the fans coast to a stop when cool.
- After being released, the fans did not restart for about 12 seconds, whatever the
  new target was. The SMC appears to enforce this; the target is accepted meanwhile.

## Where this project differs

- One curve type with any number of points; a linear ramp is a two-point curve.
- A 3 °C deadband replaces the tendency state machine.
- Below the first point the fan returns to automatic, so it can stop completely.
- Control ends when the client disconnects, and overheating forces full speed.
- The wake workaround is not reproduced.
