#!/usr/bin/env python3
"""Exercise the Linux release's SQLite preparation path without AVX."""
import argparse
import json
from pathlib import Path
import subprocess
import tempfile


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--exe', type=Path, required=True)
    parser.add_argument('--qemu', default='qemu-x86_64')
    args = parser.parse_args()
    catalog = Path(__file__).resolve().parents[1] / 'catalog.toml'
    with tempfile.TemporaryDirectory(prefix='wordlists-baseline-') as temporary:
        root = Path(temporary)
        words = root / 'words.txt'
        words.write_text('ąžuolas\nąžuolas\n', encoding='utf-8')
        command = [args.qemu, '-cpu', 'Nehalem', str(args.exe.resolve()),
                   '--config', str(catalog), '--storage-dir', str(root / 'library'), '--json',
                   'prepare', '--file', str(words), '--license', 'CC0 synthetic fixture',
                   '--case', 'original,capitalize', '--transliteration', 'both']
        result = subprocess.run(command, capture_output=True, text=True, timeout=60, check=False)
        if result.returncode:
            raise SystemExit(f'CPU baseline preparation failed ({result.returncode}): '
                             f'{result.stdout}\n{result.stderr}')
        value = json.loads(result.stdout)
        actual = Path(value['path']).read_text(encoding='utf-8').splitlines()
        expected = ['ąžuolas', 'azuolas', 'Ąžuolas', 'Azuolas']
        if actual != expected:
            raise SystemExit(f'Unexpected prepared words: {actual!r}')
    print('PASS: published preparation path works on an x86-64 CPU without AVX')


if __name__ == '__main__':
    main()
