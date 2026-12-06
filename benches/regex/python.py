import re
import time
from pathlib import Path


text = Path('data/input.txt').read_text(encoding='ascii')
pattern = re.compile('session=[0-9a-f]{12}')
replacement = 'session=[redacted]'
print(pattern.sub(replacement, text))
start = time.perf_counter_ns()
score = 0
for _ in range(24000):
    score += pattern.search(text) is not None
    first = pattern.search(text)
    score += len(first.group()) if first else 0
    score += len(pattern.sub(replacement, text))
print(score)
print((time.perf_counter_ns() - start) / 1_000_000)
