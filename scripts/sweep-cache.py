"""Store and verify reference data for diagnostic world generation sweeps."""
import hashlib
import json
import os
from pathlib import Path
import platform
import shutil
import sys
import tempfile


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


if __name__ == '__main__':
    try:
        sweep(*sys.argv[1:])
    except (OSError, ValueError, KeyError) as error:
        if not isinstance(error, FileNotFoundError):
            print(f'Ignoring sweep cache: {error}', file=sys.stderr)
        sys.exit(1)
