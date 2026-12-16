#!/usr/bin/env python3
"""Read-only release verdicts. Use plan DIR [--also blocks players] [--sweep 20803],
then heavy DIR and bench DIR independently, replay DIR after heavy, then verify DIR.
The CI and nightly workflows run on their own schedules. This tool never publishes.
"""
import argparse
import datetime
import hashlib
import json
import os
from pathlib import Path
import re
import shlex
import shutil
import subprocess as sp
import sys
import tempfile
import time

ROOT = Path(__file__).resolve().parents[1]
HEAVY = 'soulshale-test2'
BENCH = 'soulshale-minipc'
WORKFLOW = '.github/workflows/nightly.yml'


def require(condition, reason):
    if not condition:
        raise ValueError(reason)


def output(*args):
    return sp.check_output(args, text=True, cwd=ROOT).strip()


def api(url):
    return json.loads(output('gh', 'api', 'repos/{owner}/{repo}/' + url))


def write(path, data):
    tmp = path.with_suffix('.tmp')
    tmp.write_text(json.dumps(data, sort_keys=True, indent=2) + '\n')
    tmp.replace(path)


def revision(value):
    require(re.fullmatch('[a-f0-9]{40}', value), 'invalid revision')
    return value


def check_ci(sha):
    runs = api(f'actions/workflows/ci.yml/runs?head_sha={sha}&event=push&branch=dev&status=completed')
    run = runs['workflow_runs'][0]
    require(run['head_sha'] == sha and run['conclusion'] == 'success', 'dev push CI not green')
    jobs = api(f"actions/runs/{run['id']}/jobs?per_page=100")
    required = [j for j in jobs['jobs'] if j['name'] != 'Replay kit']
    require(len(required) >= 17 and jobs['total_count'] == len(jobs['jobs']) and
            all(j['conclusion'] == 'success' for j in required), 'missing or skipped CI checks')
    return run['id']


def check_nightly(plan):
    run = api('actions/workflows/nightly.yml/runs?status=completed&per_page=1')['workflow_runs'][0]
    require(run['conclusion'] == 'success', 'latest nightly failed')
    workflow = api(f"contents/{WORKFLOW}?ref={revision(run['head_sha'])}")
    require(workflow['sha'] == plan['workflow'], 'nightly used another workflow')
    prefix = f"revisions-{plan['sha']}-{plan['relay']}-300-40-{run['run_attempt']}"
    artifacts = api(f"actions/runs/{run['id']}/artifacts")['artifacts']
    require(any(a['name'] == prefix and not a['expired'] for a in artifacts),
            f"nightly {run['id']} lacks {prefix}")
    jobs = api(f"actions/runs/{run['id']}/jobs")['jobs']
    require(len(jobs) == 8 and all(j['conclusion'] == 'success' for j in jobs), 'incomplete nightly')
    require(time.time() - datetime.datetime.fromisoformat(run['created_at']).timestamp() < 36*3600,
            'stale nightly')
    return run['id']


def bench_steps(sections):
    script = (ROOT / 'scripts/testserver/provision.sh').read_text()
    groups = {}
    for line in script.split('\nsections=(\n')[1].split('\n)')[0].splitlines():
        key, *names = line.strip(' "').split()
        groups[key] = set(names)
    require(sections and set(sections) <= groups.keys(), 'unknown benchmark sections')
    named = set.union(*groups.values())
    wanted = set.union(*(groups[g] for g in sections))
    wanted.update(re.search(r'^every_night="(.*)"', script, re.M)[1].split())
    weak = re.search(r'^weak_scenarios="(.*)"', script, re.M)[1].split()
    steps, small = [], []
    for line in output('cargo', 'xtask', 'bench', 'list').splitlines():
        name = line.split()[0]
        servers = line.rsplit('(', 1)[1].rstrip(')').split(', ')
        if name in wanted or ('*' in wanted and name not in named):
            steps.extend(f'bench {name} {s}' for s in servers)
        if '1c1g' in wanted and name in weak:
            small.extend(f'weak {name} {s}' for s in servers)
    return steps + small + (['loadtest'] if 'loadtest' in wanted else [])


def make_plan(args):
    output('git', 'fetch', '-q', 'origin', 'dev')
    sha = output('git', 'rev-parse', 'origin/dev')
    require(output('git', 'rev-parse', 'HEAD') == sha, 'use a clean checkout of origin/dev')
    sections = output('ssh', BENCH, 'soulshale-bench-auto sections').split()
    latest = json.loads((ROOT / 'benchmarks/results/latest.json').read_text())
    if not latest['scenarios'].get('save'):
        sections.append('world')
    sections = list(dict.fromkeys(sections + args.also))
    heavy = re.findall(r'^\s*(?:if )?step ([a-z0-9-]+) ', (ROOT / 'scripts/testserver/nightly.sh').read_text(), re.M)
    return dict(schema=1, created=time.time(), sha=sha, tree=output('git', 'rev-parse', 'HEAD^{tree}'),
                workflow=output('git', 'rev-parse', 'HEAD:' + WORKFLOW), ci=check_ci(sha),
                layer=revision(api_repo('open-bukkit-layer', 'main')),
                relay=revision(api_repo('soulshale-relay', 'dev')),
                sections=sections, steps=bench_steps(sections), heavy=heavy, sweep=args.sweep)


def api_repo(name, branch):
    return output('gh', 'api', f'repos/hthoene/{name}/commits/{branch}', '--jq', '.sha')


def settings(plan, key):
    return dict(CHECK_SHA=revision(plan['sha']), CHECK_LAYER=revision(plan['layer']),
                CHECK_PLAN=key, CHECK_SECTIONS=','.join(plan['sections']),
                CHECK_SWEEP=str(plan['sweep']) if plan['sweep'] is not None else '',
                CHECK_STEPS=hashlib.sha256(('\n'.join(plan['steps']) + '\n').encode()).hexdigest())


def preview(directory, plan, cases, line):
    # Runs away from the measurement host. Missing samples cannot produce a verdict.
    _, kind, name, server, raw = line.split(' ', 4)
    require(f'{kind} {name} {server}' in plan['steps'], 'unexpected sample')
    run = json.loads(raw)
    case = cases.setdefault((kind, name), {})
    case[server] = run['scenarios'][name]['results'][server]
    if len(case) != sum(s.startswith(f'{kind} {name} ') for s in plan['steps']):
        return
    run['scenarios'][name]['results'] = case
    path = directory / f'preview-{kind}-{name}.json'
    write(path, run)
    command = ['cargo', 'xtask', 'bench', 'gate', path, '--scenarios', name]
    if kind == 'weak':
        command.extend(['--baseline', 'benchmarks/1c1g/results-1c1g.json',
                        '--history', 'benchmarks/1c1g/history-1c1g.json'])
    if sp.run(command, cwd=ROOT).returncode:
        print(f'FINDING preliminary gate {kind}/{name}', flush=True)


def execute(stage, directory, plan, key):
    receipt = directory / (stage + '.json')
    receipt.unlink(missing_ok=True)
    env = settings(plan, key)
    if stage == 'bench':
        cmd = ['env', *(f'{k}={v}' for k, v in env.items()), 'soulshale-bench-auto', 'tick']
        host = BENCH
    else:
        host = HEAVY
        cmd = ['systemd-run', '--quiet', '--pipe', '--wait', '--collect',
               '-p', 'MemoryMax=5G', '-p', 'MemorySwapMax=0', '-p', 'OOMPolicy=continue',
               *(f'--setenv={k}={v}' for k, v in env.items())]
        if stage == 'heavy':
            cmd += ['-p', 'RuntimeMaxSec=5h', '/usr/local/bin/soulshale-nightly', 'run']
        else:
            cmd += ['-p', 'RuntimeMaxSec=2h15min', '-p', 'CPUWeight=20',
                    '/usr/local/bin/soulshale-replay-worker', 'run']
    # A launcher installed before candidate support would silently select a moving branch.
    launcher = 'soulshale-bench-auto' if stage == 'bench' else (
        'soulshale-nightly' if stage == 'heavy' else 'soulshale-replay-worker')
    source = 'provision.sh' if stage == 'bench' else 'provision-test2.sh'
    expected = (ROOT / 'scripts/testserver' / source).read_text().split(
        f"write_if_changed /usr/local/bin/{launcher} 755 <<'EOF'\n")[1].split('\nEOF')[0]
    installed = output('ssh', host, 'sha256sum /usr/local/bin/' + launcher).split()[0]
    require(hashlib.sha256((expected + '\n').encode()).hexdigest() == installed,
            f'provision {host} from the candidate before starting {stage}')
    cases = {}
    run_id = None
    started = time.time()
    with sp.Popen(['ssh', host, shlex.join(cmd)], stdin=sp.DEVNULL, stdout=sp.PIPE, text=True) as child:
        for line in child.stdout:
            if line.startswith('MEASUREMENT '):
                try:
                    preview(directory, plan, cases, line)
                except (KeyError, ValueError, OSError) as exc:
                    print('FINDING cannot evaluate sample:', exc)
                continue
            print(line, end='', flush=True)
            match = re.fullmatch(r'CHECKED ([0-9a-fTZ-]+)', line.strip())
            if match:
                run_id = match[1]
    require(child.returncode == 0 and run_id, f'{stage} unfinished, failed or busy')
    write(receipt, dict(plan=key, run=run_id, started=started, finished=time.time()))


def verify(directory, plan, key):
    ids = {}
    for stage, hours in [('heavy', 36), ('replay', 36), ('bench', 54)]:
        receipt = json.loads((directory / (stage + '.json')).read_text())
        require(receipt['plan'] == key and plan['created'] <= receipt['started'] <= receipt['finished']
                <= time.time() < receipt['started'] + hours * 3600, f'stale or unrelated {stage}')
        ids[stage] = receipt['run']
    require(check_ci(plan['sha']) == plan['ci'], 'CI changed')
    ids['nightly'] = check_nightly(plan)
    require(re.fullmatch(r'\d{8}-\d{4}-[0-9a-f]{7}', ids['heavy']) and
            re.fullmatch(r'\d{8}-\d{6}', ids['replay']), 'invalid test run')
    heavy = '/var/lib/soulshale-nightly/' + ids['heavy']
    replay = '/opt/soulshale-work/recordings/state/events/' + ids['replay']
    detail = json.loads(output('ssh', HEAVY, f'cat {heavy}/evidence.json'))
    require(detail['plan'] == key and detail['commit'] == plan['sha'] and
            sorted(set(detail['steps']) | {'original-sweep'}) == sorted(plan['heavy']) and
            detail['layer'] == plan['layer'] and detail['sweep'] == plan['sweep'], 'heavy mismatch')
    require(output('ssh', HEAVY, f'cat {replay}/complete').split() ==
            [key, plan['sha'], ids['replay']], 'incomplete replay')
    env = {**os.environ, **settings(plan, key), 'SOULSHALE_NIGHTLY_HOST': BENCH,
           'SOULSHALE_PUBLISH_REF': plan['sha'], 'SOULSHALE_PUBLISH_DIR': str(directory / 'gate')}
    history = directory / f'gate-{time.time_ns()}.log'
    with history.open('x') as log:
        gate = sp.run(['bash', 'scripts/bench/publish-nightly.sh', '--check-run', ids['bench']],
                      env=env, stdout=log, stderr=sp.STDOUT)
    print(history.read_text())
    status = sp.run(['bash', 'scripts/nightly-status.sh'])
    require(not gate.returncode and not status.returncode, 'open release findings')
    require(output('git', 'rev-parse', 'origin/dev') == plan['sha'], 'dev moved, check new revision')
    print('Checks passed for', plan['sha'], ids, 'No publication performed.')


def sweep_commands(folder):
    report = (folder / 'worldgen-sweep.md').read_text()
    seed = re.search(r'--seed (\d+)', report)[1]
    commands = []
    for kind, world, x, z, size, total, equal in re.findall(
            r'\| (\w+) seed (-?\d+) chunks (-?\d+),(-?\d+) \+(\d+) \| (\d+) \| (\d+) ', report):
        if total != equal:
            commands.append(['worldgen', 'sweep', '--world-seed', world, '--kinds', kind,
                             '--area', f'{x},{z},{size}'])
    commands.append(['worldgen', 'sweep', '--seed', seed, '--seeds', '4'])
    return commands


def diagnose(args):
    folder, step = args.directory, args.step
    require(re.fullmatch('[a-z0-9_-]+', step), 'invalid step')
    sha = output('git', 'rev-parse', 'HEAD')
    base = ROOT / 'target/diagnose'
    base.mkdir(parents=True, exist_ok=True)
    job = Path(tempfile.mkdtemp(dir=base, prefix=step + '-'))
    print('Diagnostic output:', job, flush=True)
    home, checkout = job / 'home', job / 'src'
    home.mkdir()
    (job / 'tmp').mkdir()
    env = {**os.environ, 'HOME': str(home), 'TMPDIR': str(job / 'tmp'), 'CHECK_SHA': sha,
           'CARGO_HOME': os.getenv('CARGO_HOME', str(Path.home() / '.cargo')),
           'RUSTUP_HOME': os.getenv('RUSTUP_HOME', str(Path.home() / '.rustup')),
           'SWEEP_REFERENCES': str(base / 'references'), 'XDG_CACHE_HOME': str(home / '.cache')}
    for k in ('CHECK_PLAN', 'CARGO_TARGET_DIR', 'SOULSHALE_CACHE', 'SOULSHALE_PARITY_PROFILE'):
        env.pop(k, None)
    env['CARGO_TARGET_DIR'] = str(base / 'build')
    env['SOULSHALE_DIAGNOSE'] = '1'
    if (folder / 'steps.txt').exists() or (folder / 'done.txt').exists():
        steps = folder / 'steps.txt'
        if steps.exists():
            plan = steps.read_text().splitlines()
        else:
            plan = [line.split('\t')[0] for line in (folder / 'done.txt').read_text().splitlines()]
        if step == 'loadtest' and step in plan:
            commands = [['loadtest', '--steps', '1000,2000,2500']]
        else:
            group = [s.split() for s in plan if s.startswith(('bench ' + step + ' ', 'weak ' + step + ' '))]
            require(group, 'scenario not in run')
            commands = [['bench', 'probe']] if step == 'proxy' else []
            for kind in sorted({s[0] for s in group}):
                cmd = ['bench', step]
                if kind == 'weak':
                    cmd += ['--limits', '1c1g']
                if step in ('spread', 'weak'):
                    cmd += ['--repeat', '3']
                commands.append(cmd)
    elif step == 'worldgen-sweep':
        commands = sweep_commands(folder)
    elif step == 'parity-fuzz':
        require(args.extra and args.extra[0].isdigit(), 'provide the failing seed')
        commands = [['parity', 'fuzz', '--seed', args.extra[0], '--count', '1', '--report-divergences']]
        if len(args.extra) > 1:
            commands.append(['parity', 'fuzz', '--replay', str(Path(args.extra[1]).resolve()), '--report-divergences'])
    else:
        event = json.loads((folder / 'events' / (step + '.json')).read_text())
        recorded = event['args']
        require(event['step'] == step and recorded, 'unsupported or missing step')
        if step == 'parity-coverage' and '--history' in recorded:
            recorded = recorded[:recorded.index('--history')]
        if recorded[:1] == ['--ticks']:
            require(args.extra and len(recorded) == 10 and
                    recorded[2:4] == ['--segments', '--resyncs'] and recorded[5] == '--shrink-rounds'
                    and recorded[7] == '--jobs' and recorded[9] == '--report-divergences'
                    and all(recorded[i].isdigit() for i in [1, 4, 6, 8]), 'provide the recording')
            rec = Path(args.extra[0]).resolve()
            require(rec.name == step and (rec / 'packets.jsonl').is_file(), 'recording mismatch')
            shutil.copytree(rec, job / step, ignore=shutil.ignore_patterns('replay'))
            env['SOULSHALE_PARITY_PROFILE'] = 'release-fast'
            commands = [['parity', 'replay', str(job / step), *recorded]]
        else:
            require(recorded[:2] == ['cargo', 'xtask'] and recorded[2] in
                    ('parity', 'light', 'roundtrip', 'robustness', 'multiversion') and
                    all(re.fullmatch('[a-zA-Z0-9_/-]+', arg) and not arg.startswith('/') and
                        arg not in ('--adopt', '--history', '--progress', '--session', '--vanilla-cache')
                        for arg in recorded), 'unsupported diagnostic step')
            commands = [recorded[2:]]
    sp.run(['git', 'worktree', 'add', '--detach', checkout, sha], check=True)
    try:
        if step.startswith('parity-') and (folder / 'coverage.json').exists():
            coverage = checkout / 'target/parity-coverage'
            coverage.mkdir(parents=True)
            shutil.copy(folder / 'coverage.json', coverage)
        failed = False
        for i, command in enumerate(commands):
            print(shlex.join(['cargo', 'xtask', *command]), flush=True)
            result = sp.run(['cargo', 'xtask', *command], cwd=checkout, env=env)
            failed |= result.returncode != 0
            if command[:2] == ['bench', step] and not result.returncode:
                files = list((checkout / 'target/bench').glob('*/results.json'))
                require(len(files) == 1, 'missing or ambiguous diagnostic result')
                cmd = ['cargo', 'xtask', 'bench', 'gate', files[0], '--scenarios', step]
                if '--limits' in command:
                    cmd += ['--baseline', 'benchmarks/1c1g/results-1c1g.json',
                            '--history', 'benchmarks/1c1g/history-1c1g.json']
                failed |= sp.run(cmd, cwd=checkout, env=env).returncode != 0
            for name in ('worldgen-sweep', 'light-sweep', 'parity-fuzz', step, 'bench', 'loadtest'):
                report = checkout / 'target' / name
                if report.is_dir():
                    report.rename(job / f'{i}-{name}')
        require(not failed, 'diagnostic findings')
    finally:
        sp.run(['git', 'worktree', 'remove', '--force', checkout], check=True)
        shutil.rmtree(home)
        shutil.rmtree(job / 'tmp')


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('action', choices=['plan', 'heavy', 'replay', 'bench', 'verify', 'diagnose'])
    parser.add_argument('directory', type=Path)
    parser.add_argument('step', nargs='?')
    parser.add_argument('extra', nargs='*')
    parser.add_argument('--also', nargs='+', default=[])
    parser.add_argument('--sweep', type=int)
    args = parser.parse_args()
    args.directory = args.directory.resolve()
    os.chdir(ROOT)
    if args.action == 'diagnose':
        require(args.step, 'provide a step')
        return diagnose(args)
    require(not output('git', 'status', '--porcelain', '--untracked-files=no'), 'dirty checkout')
    path = args.directory / 'plan.json'
    if args.action == 'plan':
        plan = make_plan(args)
        args.directory.mkdir(parents=True, exist_ok=False)
        write(path, plan)
        print(path.read_text())
        return
    plan = json.loads(path.read_text())
    key = hashlib.sha256(path.read_bytes()).hexdigest()
    require(plan['sha'] == output('git', 'rev-parse', 'HEAD') and
            plan['tree'] == output('git', 'rev-parse', 'HEAD^{tree}'), 'wrong checkout')
    require(plan['schema'] == 1 and plan['workflow'] == output('git', 'rev-parse', 'HEAD:' + WORKFLOW),
            'plan schema or workflow changed')
    if args.action == 'verify':
        verify(args.directory, plan, key)
    else:
        execute(args.action, args.directory, plan, key)


if __name__ == '__main__':
    try:
        main()
    except (OSError, sp.CalledProcessError, ValueError, IndexError, KeyError) as error:
        sys.exit(f'Check incomplete: {error}')
