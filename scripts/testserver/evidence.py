"""Atomic per-step records. Only the complete release check can certify a revision."""
import hashlib
import json
import os
from pathlib import Path
import platform
import re
import shutil
import sys
import tempfile
import time


def digest(path):
    with open(path, 'rb') as f:
        return hashlib.file_digest(f, 'sha256').hexdigest()


def contents(root, follow_files=False):
    root = Path(root)
    if root.is_file():
        return digest(root)
    if not root.is_dir():
        raise ValueError(f'missing input {root}')
    files = {}
    for folder, dirs, names in os.walk(root, onerror=raise_error):
        for name in dirs + names:
            path = Path(folder, name)
            if path.is_symlink() and not (follow_files and path.is_file()):
                raise ValueError(f'unresolved link {path}')
            files[str(path.relative_to(root))] = None if path.is_dir() else digest(path)
    return fingerprint(files)


def raise_error(error):
    raise error


def fingerprint(data):
    return hashlib.sha256(json.dumps(data, sort_keys=True).encode()).hexdigest()


def write(path, data):
    path = Path(path)
    path.parent.mkdir(parents=True, exist_ok=True)
    with tempfile.NamedTemporaryFile(dir=path.parent, mode='w', delete=False) as f:
        json.dump(data, f, sort_keys=True)
    os.replace(f.name, path)


def runtime():
    java = Path(shutil.which('java')).resolve().parent.parent
    return [platform.platform(), platform.machine(), os.cpu_count(),
            {k: os.getenv(k) for k in ('LANG', 'TZ', 'LC_ALL', 'JDK_JAVA_OPTIONS',
                                       'JAVA_TOOL_OPTIONS', '_JAVA_OPTIONS')},
            digest(java / 'bin/java'), digest(java / 'lib/modules'), digest(java / 'lib/server/libjvm.so')]


def progress(partial, recording, driver, *options):
    # The driver resumes by scenario name. Never give it another build's progress.
    folder = Path(partial)
    key = fingerprint([3, os.environ['CHECK_SHA'], digest(driver), contents(recording),
                       runtime(), options, contents('data/vanilla'), contents('tools/extractor/src'),
                       os.getenv('CHECK_PLAN'), os.getenv('SOULSHALE_PARITY_PROFILE')])
    identity = folder / 'identity'
    if not identity.exists() or identity.read_text() != key:
        (folder / 'progress.jsonl').unlink(missing_ok=True)
        identity.write_text(key)
    print(key)


def event(folder, name, started, rc, report, *args):
    folder = Path(folder)
    report = Path(report)
    data = dict(run=folder.name, commit=os.environ['CHECK_SHA'], plan=os.getenv('CHECK_PLAN'),
                step=name, started=int(started), finished=int(time.time()), exit=int(rc),
                report=report.name, args=args if args[:2] != ('bash', '-c') else [])
    if report.is_file():
        data['sha256'] = digest(report)
    write(folder / 'events' / (name + '.json'), data)
    if int(rc) or 'sha256' not in data:
        print(f'FINDING {folder.name} {name} {data["commit"]} exit={rc} {report}', flush=True)


def sweep(mode, folder, java, classpath, inline, *jobs):
    # Diagnostics only. The release sweep always generates its own reference.
    java = Path(shutil.which(java)).resolve()
    root = Path(os.environ['SWEEP_REFERENCES'])
    identity = [1, runtime(), contents(java.parent.parent, follow_files=True), jobs, digest(inline),
                [contents(p) for p in classpath.split(os.pathsep)], digest(__file__),
                digest('xtask/src/worldgen.rs'), digest('data/vanilla/version.toml')]
    key = fingerprint(identity)
    entry = root / key
    folder = Path(folder)
    expected = {job.replace(':', '_') + '.bin.gz' for job in jobs[1:]}
    if mode == 'restore':
        saved = json.loads((entry / 'metadata').read_text())
        if saved['key'] != key or contents(entry / 'data') != saved['hash']:
            raise ValueError('invalid sweep reference')
        with tempfile.TemporaryDirectory(dir=folder.parent) as tmp:
            copy = Path(tmp, 'data')
            shutil.copytree(entry / 'data', copy)
            if contents(copy) != saved['hash'] or {p.name for p in copy.iterdir()} != expected:
                raise ValueError('incomplete sweep reference')
            os.replace(copy, folder)
    elif mode == 'store' and {p.name for p in folder.iterdir()} == expected:
        root.mkdir(parents=True, exist_ok=True)
        with tempfile.TemporaryDirectory(dir=root) as tmp:
            dest = Path(tmp, 'entry')
            shutil.copytree(folder, dest / 'data')
            write(dest / 'metadata', dict(key=key, hash=contents(folder), origin=os.getenv('CHECK_SHA')))
            if not entry.exists():
                os.rename(dest, entry)


def replay_complete(directory, state):
    folder = Path(directory)
    plan, sha = os.environ['CHECK_PLAN'], os.environ['CHECK_SHA']
    if not (folder / 'drained').exists():
        sys.exit('remaining replay work')
    entries = {}
    # A release plan can span multiple worker windows. An empty last window
    # cannot erase an incomplete recording or a failed attempt from an earlier one.
    for batch in sorted(folder.parent.glob('*/inputs')):
        if not (batch.parent / 'plan').is_file() or (batch.parent / 'plan').read_text().strip() != plan:
            continue
        for line in batch.read_text().splitlines():
            name, identity = line.split()
            entries[name] = (batch.parent, identity)
    for name, (batch, identity) in entries.items():
        record = json.loads((batch / 'events' / (name + '.json')).read_text())
        result = json.loads((Path(state) / 'state/results' / (name + '.json')).read_text())
        if (record['plan'] != plan or record['commit'] != sha or record['exit']
                or result.get('plan') != plan or result.get('commit') != sha
                or result.get('run') != batch.name or result.get('identity') != identity
                or record['sha256'] != digest(batch / (name + '.md'))
                or not result.get('results')):
            sys.exit(f'unverified replay {name}')
    for kept in (Path(state) / 'kept').iterdir():
        if kept.is_dir() and kept.name not in entries:
            sys.exit(f'kept recording not rechecked: {kept.name}')
    write(folder / 'checked.json', {k: v[1] for k, v in entries.items()})


def finish(directory):
    folder = Path(directory)
    for name in ['worldgen-sweep.md', 'light-sweep.md', 'coverage.json', 'plugin-load.md',
                 'weak-hardware.json', 'weak-128mib.json', 'client-parity/result.json',
                 'parity-generated/summary.md', 'parity-game-systems/summary.md',
                 'parity-determinism/summary.md', 'parity-fluids/summary.md',
                 'parity-soak/summary.md', 'parity-fuzz/summary.md']:
        if not (folder / name).stat().st_size:
            sys.exit(f'empty heavy report {name}')
    sha = os.environ['CHECK_SHA']
    plan = os.environ['CHECK_PLAN']
    layer = os.environ['CHECK_LAYER']
    steps = re.findall(r'^\s*(?:if )?step ([a-z0-9-]+) ', Path('scripts/testserver/nightly.sh').read_text(), re.M)
    actual = []
    summary = (folder / 'summary.md').read_text()
    if not re.search(r'^Finished ', summary, re.M) or re.search(
            r'^## .* \(unregistered\)$|^Unregistered divergences: [1-9]', summary, re.M):
        sys.exit('incomplete or unregistered heavy findings')
    for path in (folder / 'events').glob('*.json'):
        data = json.loads(path.read_text())
        name = data['step']
        if (data['exit'] or data['commit'] != sha or data['plan'] != plan or
                data['sha256'] != digest(folder / (name + '.log')) or
                f'| {name} | ok |' not in summary):
            sys.exit(f'inconsistent heavy step {name}')
        actual.append(name)
    sweep = os.getenv('CHECK_SWEEP')
    if sweep:
        if f'--seed {sweep}`)' not in (folder / 'original-sweep.md').read_text():
            sys.exit('missing original seed group')
        if 'original-sweep' not in actual and digest(folder / 'original-sweep.md') != digest(folder / 'worldgen-sweep.md'):
            sys.exit('missing original sweep')
    elif 'original-sweep' in actual:
        sys.exit('unexpected original sweep')
    if 'original-sweep' not in actual:
        steps.remove('original-sweep')
    if sorted(actual) != sorted(steps):
        sys.exit('missing heavy checks')
    for name in ['layer.sha', 'bukkit.sha']:
        if (folder / name).read_text().strip() != layer:
            sys.exit('layer revision changed')
    write(folder / 'evidence.json', dict(plan=plan, commit=sha, layer=layer,
                                        sweep=int(sweep) if sweep else None, steps=actual))
    print('CHECKED', folder.name)


if __name__ == '__main__':
    method, *args = sys.argv[1:]
    try:
        {'replays': replay_complete, 'finish': finish, 'progress': progress, 'event': event, 'sweep': sweep}[method](*args)
    except (OSError, ValueError, KeyError) as error:
        if method != 'sweep':
            raise
        if not isinstance(error, FileNotFoundError):
            print(f'Ignoring sweep cache: {error}', file=sys.stderr)
        sys.exit(1)
