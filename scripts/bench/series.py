"""Check the series before combining any measurements. A step exit alone is insufficient."""
import hashlib
import json
import os
from pathlib import Path
import re
import subprocess
import sys
import time
import tomllib


def require(condition, reason):
    if not condition:
        raise ValueError(reason)


def read(path):
    return json.loads(path.read_text())


def file_hash(path, algorithm='sha256'):
    with open(path, 'rb') as f:
        return hashlib.file_digest(f, algorithm).hexdigest()


def inputs(root, folder):
    config = (root / 'scripts/testserver/provision.sh').read_text()
    pins = dict(re.findall(r'^([A-Z_0-9]+)=([\w.-]+)$', config, re.M))
    vanilla = tomllib.loads((root / 'data/vanilla/version.toml').read_text())
    jars = {
        'velocity-loadtest/velocity.jar': (pins['VELOCITY_JAR'], pins['VELOCITY_SHA256']),
        'paper-loadtest/paper.jar': (f"paper-{pins['PAPER_VERSION']}-{pins['PAPER_BUILD']}.jar", pins['PAPER_SHA256']),
        'vanilla-loadtest/server.jar': (f"server-{vanilla['id']}.jar", vanilla['server_jar_sha1']),
    }
    hashes = {}
    for link, (name, expected) in jars.items():
        path = Path('/opt', link).resolve(strict=True)
        require(path.name == name and file_hash(path, 'sha1' if len(expected) == 40 else 'sha256') == expected,
                f'{link} does not match {name}')
        hashes[link] = file_hash(path)
    for name in ['sha', 'code', 'sections.txt', 'steps.txt']:
        hashes[name] = file_hash(folder / name)
    for name in ['soulshale-bench', 'soulshale-bench-auto']:
        hashes[name] = file_hash(Path('/usr/local/bin', name))
    hashes['kernel'] = os.uname().release
    for name in ['xtask', 'soulshale-proxy', 'examples/chunk_bench']:
        profile = 'debug' if name == 'xtask' else 'release-fast'
        hashes[name] = file_hash(root / 'target' / profile / name)
    hashes['jdk'] = subprocess.check_output(['java', '-version'], stderr=subprocess.STDOUT, text=True)
    require(subprocess.check_output(['git', 'rev-parse', 'HEAD'], cwd=root, text=True).strip()
            == (folder / 'sha').read_text().strip(), 'checkout changed')
    return hashes


def expected(folder):
    steps = (folder / 'steps.txt').read_text().splitlines()
    require(steps and len(steps) == len(set(steps)), 'empty or duplicate steps')
    return steps


def measurement(folder, step):
    kind, scenario, server = step.split()
    require(kind in ('bench', 'weak') and re.fullmatch(r'[a-z0-9-]+ [a-z0-9-]+', f'{scenario} {server}'), step)
    weak_series = kind == 'weak'
    path = folder / ('steps-1c1g' if weak_series else 'steps') / f'{scenario}-{server}.json'
    run = read(path)
    sha = (folder / 'sha').read_text().strip()
    code = (folder / 'code').read_text().strip()
    require(run['dirty'] is False and run['commit'] == sha[:12] and run['code_commit'] == code[:12],
            f'{step} revision mismatch')
    require(list(run['scenarios']) == [scenario], step)
    case = run['scenarios'][scenario]
    require(case['commit'] == code[:12] and list(case['results']) == [server], step)
    result = case['results'][server]
    expected_profile = '1c1g' if weak_series or scenario == 'weak' else '4c8g'
    require(result['limits']['profile'] == expected_profile, f'{step} limits')
    return path, run, result


def event(folder, step, rc, started, source):
    record = dict(step=step, exit=int(rc), started=int(started), finished=int(time.time()),
                  commit=(folder / 'sha').read_text().strip(), run=folder.name)
    # The load test builds with a different feature set from the proxy suite.
    record['binaries'] = {name: file_hash(Path(source, 'target/release-fast', name))
                          for name in ['loadbot', 'soulshale']}
    if step != 'loadtest':
        path, run, result = measurement(folder, step)
        record.update(report=path.name, status=result['status'], sha256=file_hash(path))
        if os.getenv('CHECK_PLAN'):
            print('MEASUREMENT', step, json.dumps(run, separators=(',', ':')))
    else:
        record.update(report='loadtest.log', sha256=file_hash(folder / 'logs/loadtest.log'))
    key = step.replace(' ', '-')
    temp = folder / 'events' / (key + '.tmp')
    temp.parent.mkdir(exist_ok=True)
    temp.write_text(json.dumps(record))
    temp.replace(temp.with_suffix('.json'))
    require(not int(rc) and record.get('status') not in ('unsupported', 'error'),
            f"{step}: exit {rc}, {record.get('status')}")


def validate(folder, complete, strict):
    plan = expected(folder)
    done = [line.split('\t') for line in (folder / 'done.txt').read_text().splitlines()]
    require(len(done) <= len(plan) and (not complete or len(done) == len(plan)), 'incomplete series')
    hardware = binaries = None
    files = set()
    for want, row in zip(plan, done):
        step, rc, seconds = row
        require(step == want and seconds.isdigit(), f'expected {want}, got {row}')
        evidence = read(folder / 'events' / (step.replace(' ', '-') + '.json'))
        require(evidence['step'] == step and evidence['exit'] == int(rc) and
                evidence['commit'] == (folder / 'sha').read_text().strip(), step)
        if strict:
            require(rc == '0', f'{step} failed')
        if step == 'loadtest':
            path = folder / 'logs/loadtest.log'
        else:
            path, run, _ = measurement(folder, step)
            binaries = binaries or evidence['binaries']
            require(binaries == evidence['binaries'], f'{step} binaries changed')
            hardware = hardware or run['hardware']
            require(hardware and hardware == run['hardware'], f'{step} hardware changed')
            files.add(path)
        require(evidence['sha256'] == file_hash(path), f'{step} changed')
    require(files == set(folder.glob('steps*/*.json')), 'unexpected raw measurements')


def main(command, directory, *args):
    folder = Path(directory)
    if command == 'event':
        event(folder, *args)
        return
    root = Path(args[0])
    path = folder / 'inputs.json'
    current = inputs(root, folder)
    if command == 'begin' and not path.exists():
        require(not (folder / 'done.txt').stat().st_size, 'cannot resume a legacy series')
        path.write_text(json.dumps(current, sort_keys=True))
    require(read(path) == current, 'series inputs changed')
    validate(folder, command == 'end', bool(os.getenv('CHECK_PLAN')) and command == 'end')


if __name__ == '__main__':
    try:
        main(*sys.argv[1:])
    except (OSError, ValueError, KeyError, TypeError) as error:
        sys.exit(f'series: {error}')
