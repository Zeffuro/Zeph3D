import math
import struct
import wave
from pathlib import Path


def main():
    rate = 48_000
    notes = [392.0, 523.25, 587.33, 659.25, 587.33, 523.25, 440.0, 523.25]
    samples = []
    for frequency in notes:
        for frame in range(rate // 2):
            time = frame / rate
            phase = math.tau * frequency * time
            envelope = min(time / 0.020, 1.0, (0.5 - time) / 0.080)
            chime = (
                0.46 * math.sin(phase)
                + 0.12 * math.sin(2 * phase) * math.exp(-7 * time)
                + 0.05 * math.sin(3 * phase) * math.exp(-14 * time)
            )
            samples.append(round(32767 * chime * envelope * math.exp(-2 * time)))

    path = Path(__file__).resolve().parents[1] / "assets" / "audio" / "showcase-chime.wav"
    path.parent.mkdir(parents=True, exist_ok=True)
    with wave.open(str(path), "wb") as target:
        target.setparams((1, 2, rate, 0, "NONE", "not compressed"))
        target.writeframes(struct.pack(f"<{len(samples)}h", *samples))


if __name__ == "__main__":
    main()
