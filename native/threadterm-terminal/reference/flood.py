"""Write 24 MiB of distinct printable lines to a real console in bounded batches."""
import base64
import msvcrt
import random
import sys
import time

rng = random.Random(21)
typed = 0
for batch in range(256):
    while msvcrt.kbhit():
        if msvcrt.getwch() == '~':
            typed += 1
    lines = [base64.b64encode(rng.randbytes(72)).decode('ascii') for _ in range(1024)]
    if typed:
        # Repeat the child process's echo so a sampled viewport still contains it.
        lines[::16] = [f'TTQA-KEY-{typed:06d}'] * 64
    sys.stdout.write('\n'.join(lines) + '\n')
    sys.stdout.flush()
    time.sleep(.01)
print('TTQA-FLOOD-END', flush=True)
