"""Run Arke's listing and window benchmarks on deterministic temporary macOS fixtures."""

import argparse
import concurrent.futures
import json
import math
import os
from pathlib import Path
import re
import shutil
import statistics
import sys
import struct
import subprocess
import tempfile
import time
import zlib


def clean_environment(root):
    env = dict(os.environ, RUST_LOG='warn', ARKE_LOG_STDERR='1')
    for override in ('ARKE_FRAME_LOG', 'ARKE_OLD_LISTING', 'ARKE_THEME', 'ARKE_LANG'):
        env.pop(override, None)
    env.update(
        XDG_CONFIG_HOME=str(root / 'config'),
        XDG_STATE_HOME=str(root / 'state'),
        XDG_CACHE_HOME=str(root / 'cache'),
        TMPDIR=str(root),
    )
    return env


def png_payload():
    def chunk(tag, data):
        size = struct.pack('>I', len(data))
        checksum = struct.pack('>I', zlib.crc32(tag + data))
        return size + tag + data + checksum

    width, height = 32, 24
    header = struct.pack('>IIBBBBB', width, height, 8, 2, 0, 0, 0)
    pixels = (b'\0' + b'\x63\x8b\xbf' * width) * height
    return (
        b'\x89PNG\r\n\x1a\n'
        + chunk(b'IHDR', header)
        + chunk(b'IDAT', zlib.compress(pixels))
        + chunk(b'IEND', b'')
    )


def make_fixture(path, count):
    path.mkdir()
    png = png_payload()
    contents = b'Arke deterministic listing fixture\n'

    def fill(start):
        byte_count = 0
        for i in range(start, count, 4):
            value = (i * 2_654_435_761) % 1_000_000
            patterns = ('Report {} final.txt', 'Doc_{:06}.log', 'notes-{}.md', 'Data{}')
            name = patterns[i % 4].format(value)
            if i % 100 == 1:
                name, data = f'Photo_{value:06}.png', png
            else:
                data = contents
            with (path / name).open('xb') as file:
                file.write(data)
            byte_count += len(data)
        return byte_count

    with concurrent.futures.ThreadPoolExecutor(max_workers=4) as threads:
        total_bytes = sum(threads.map(fill, range(4)))
    assert sum(1 for _ in path.iterdir()) == count
    return total_bytes


def case_sensitive(path):
    base = path / 'CaseProbe'
    base.touch(exist_ok=False)
    return not (path / 'caseprobe').exists()


def child(command, capture, timeout):
    with capture.open('xb') as log:
        launched_at = time.time_ns() / 1e6
        start = time.monotonic()
        process = subprocess.Popen(
            command, stdout=log, stderr=subprocess.STDOUT, env=clean_environment(capture.parent)
        )
        try:
            deadline = start + timeout
            while time.monotonic() < deadline:
                pid, status, usage = os.wait4(process.pid, os.WNOHANG)
                if pid:
                    process.returncode = os.waitstatus_to_exitcode(status)
                    if process.returncode != 0:
                        raise RuntimeError(f'process exited with status {process.returncode}')
                    return launched_at, usage, time.monotonic() - start
                time.sleep(0.01)
            raise RuntimeError(f'process timed out after {timeout}s')
        finally:
            if process.returncode is None:
                process.kill()
                process.wait()


def run_trial(binary, folder, count, mode, root, timeout):
    report = root / 'report.txt'
    command = [
        str(binary), str(folder), '--bench', mode, '--bench-out', str(report), '--no-resident'
    ]
    launched_at, usage, elapsed = child(command, root / 'process.log', timeout)
    if not report.is_file():
        raise RuntimeError(f'{mode} exited without its benchmark report')
    report_text = report.read_text()
    if not report_text.endswith('\n\n'):
        raise RuntimeError(f'{mode} produced an incomplete benchmark report')
    values = dict(line.split(': ', 1) for line in report_text.splitlines() if ': ' in line)
    count_key = 'items' if mode == 'list' else 'entries'
    if int(values.get(count_key, -1)) != count:
        raise RuntimeError(f'{mode} listed {values.get(count_key)} items, expected {count}')
    metrics = {
        key: float(value)
        for key, value in values.items()
        if key.endswith('_ms') and re.fullmatch(r'-?\d+(\.\d+)?', value)
    }
    if mode == 'list' and int(values.get('service_items', -1)) != count:
        raise RuntimeError(f'DirService listed {values.get("service_items")} items, expected {count}')
    if mode != 'list':
        for phase in ('frame', 'entries_frame', 'listing'):
            wall = metrics.pop(f'first_{phase}_unix_ms') - launched_at
            if not 0 <= wall <= elapsed * 1e3:
                raise RuntimeError(f'implausible first {phase} timestamp')
            metrics[f'process_to_first_{phase}_ms'] = wall
        metrics['media_loaded'] = int(values['media_loaded'])
    if mode in ('scroll', 'scroll-grid'):
        for key in ('scroll_frame_limit', 'scroll_rows_per_step'):
            metrics[key] = int(values[key])
        for key in ('scroll_frames', 'rows_build_ms'):
            pairs = dict(item.split('=', 1) for item in values[key].split())
            if int(pairs['n']) == 0:
                # The grid renders tile rows, which do not record details-list row build times.
                if mode != 'scroll-grid' or key != 'rows_build_ms':
                    raise RuntimeError(f'{mode} reported no {key} samples')
            for field, value in pairs.items():
                metrics[f'{key}_{field}'] = float(value)
        if metrics['scroll_frames_n'] > metrics['scroll_frame_limit']:
            raise RuntimeError(f'{mode} exceeded the frame budget recorded in its report')
        metrics['scroll_frames_over_33ms'] = int(values['scroll_frames_over_33ms'])
    metrics['peak_process_mib'] = usage.ru_maxrss / 2**20
    metrics['process_cpu_ms'] = (usage.ru_utime + usage.ru_stime) * 1e3
    if mode == 'list' and (listing_peak := int(values.get('peak_working_set_bytes', -1))) > 0:
        metrics['peak_through_direct_listing_mib'] = listing_peak / 2**20
    return metrics


def percentiles(values):
    ordered = sorted(values)
    p95_index = math.ceil(0.95 * len(ordered)) - 1
    return {
        'p50': round(statistics.median(ordered), 2),
        'p95': round(ordered[p95_index], 2),
        'max': round(ordered[-1], 2),
    }


def main():
    cli = argparse.ArgumentParser()
    cli.add_argument('binary', type=Path)
    cli.add_argument('--counts', default=[10_000, 100_000], nargs='+', type=int)
    modes = ['list', 'startup', 'scroll', 'scroll-grid']
    cli.add_argument('--modes', default=modes, nargs='+', choices=modes)
    cli.add_argument('--rounds', type=int, default=10)
    cli.add_argument('--timeout', type=int, default=60, help='maximum seconds per process')
    opts = cli.parse_args()
    if sys.platform != 'darwin':
        cli.error('this runner requires macOS and uses Darwin wait4 memory units')
    if min(opts.counts) <= 0 or opts.rounds <= 0 or opts.timeout <= 0:
        cli.error('counts, rounds, and timeout must be positive')
    binary = opts.binary.resolve()
    if not binary.is_file() or not os.access(binary, os.X_OK):
        cli.error('pass the path to the executable from the macOS release build')
    if any((binary.parent / marker).exists() for marker in ('portable', 'portable.txt', 'data')):
        cli.error('use an executable without portable-mode data or markers beside it')
    failed = False
    with tempfile.TemporaryDirectory(prefix='arke-macos-bench-', dir='/private/tmp') as directory:
        root = Path(directory)
        free = shutil.disk_usage(root).free
        if free < max(opts.counts) * 65536:
            cli.error('insufficient free disk space for the fixture')
        print(json.dumps({
            'free_gib': round(free / 2**30, 2),
            'case_sensitive': case_sensitive(root),
            'loadavg': os.getloadavg(),
            'cache': 'One warmup per case. Fresh process per trial with OS and Metal caches intact.',
            'rounds': opts.rounds,
        }), flush=True)
        for count in opts.counts:
            folder = root / f'fixture-{count}'
            byte_count = make_fixture(folder, count)
            print(json.dumps({
                'fixture_count': count,
                'fixture_bytes': byte_count,
                'fixture_png_count': (count + 98) // 100,
            }), flush=True)
            for mode in opts.modes:
                trials = []
                for trial in range(opts.rounds + 1):
                    with tempfile.TemporaryDirectory(prefix='run-', dir=root) as run_dir:
                        scratch = Path(run_dir)
                        try:
                            values = run_trial(binary, folder, count, mode, scratch, opts.timeout)
                        except (OSError, RuntimeError, KeyError, ValueError) as err:
                            log = scratch / 'process.log'
                            output = log.read_text(errors='replace')[-1000:] if log.exists() else ''
                            home = str(Path.home())
                            print(json.dumps({
                                'mode': mode,
                                'count': count,
                                'trial': trial,
                                'error': str(err).replace(str(root), '<bench-temp>').replace(home, '<home>'),
                                'output': output.replace(str(root), '<bench-temp>').replace(home, '<home>'),
                            }), file=sys.stderr, flush=True)
                            failed = True
                            break
                    if trial:
                        trials.append(values)
                        print(json.dumps({'mode': mode, 'count': count, 'trial': trial, 'metrics': values}), flush=True)
                if not trials:
                    continue
                summary = {k: percentiles([trial[k] for trial in trials]) for k in trials[0]}
                print(json.dumps({
                    'mode': mode, 'count': count, 'trials': len(trials), 'summary': summary,
                }), flush=True)
    return int(failed)


if __name__ == '__main__':
    raise SystemExit(main())
