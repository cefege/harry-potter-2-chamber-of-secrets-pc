#!/usr/bin/env python3
"""Capture real retail save notifications in a private replay sandbox.

The three scenarios are independent runs: asynchronous success, synchronous
success, and a filesystem commit-failure candidate. Captures need human review;
frame and file timestamps are not the notification's monotonic clock. Overlay
checks establish integrity against its manifest, not original-media authenticity.
"""
from __future__ import annotations

import argparse
import hashlib
import json
import os
from pathlib import Path
import re
import subprocess
import time

import InputScriptSmoke as replay
import RetailStockSettingsSmoke as stock

ROOT = Path(__file__).resolve().parent.parent
BINDINGS = ('F8=OPEN Adv1Willow', 'F5=SAVEGAME 9', 'F6=SAVEGAME 8')


def sha256(path: Path) -> str:
    digest = hashlib.sha256()
    with path.open('rb') as stream:
        for chunk in iter(lambda: stream.read(1024 * 1024), b''):
            digest.update(chunk)
    return digest.hexdigest()


def manifest_identity(root: Path) -> dict:
    manifest_path = root / 'overlay-manifest.json'
    checksum_path = root / 'overlay-checksums.txt'
    manifest = json.loads(manifest_path.read_text(encoding='utf-8'))
    entries = manifest.get('entries')
    provenance = manifest.get('provenance', {})
    if (manifest.get('format') != 'hp2-retail-data-overlay'
            or manifest.get('profile') != 'retail-only'
            or not isinstance(entries, list) or not entries
            or manifest.get('summary', {}).get('entry_count') != len(entries)
            or provenance.get('prototype_asset_entry_count') != 0
            or provenance.get('prototype_template_input_count') != 0):
        raise ValueError('expected a complete retail-only overlay without prototype inputs')
    seen = set()
    required = {'maps/startup.unr', 'maps/privetdr.unr', 'maps/adv1willow.unr',
                'system/default.ini', 'system/defuser.ini', 'system/engine.u', 'system/hgame.u'}
    for entry in entries:
        name = entry.get('path', '')
        rel = Path(name)
        folded = name.casefold()
        if (not name or rel.is_absolute() or '..' in rel.parts or folded in seen
                or entry.get('source') not in ('retail', 'generated')):
            raise ValueError(f'unsafe, duplicate, or non-retail overlay entry: {name!r}')
        seen.add(folded)
        path = (root / rel).resolve(strict=True)
        if not path.is_relative_to(root) or not path.is_file():
            raise ValueError(f'overlay entry escapes root or is not a file: {name}')
        if path.stat().st_size != entry.get('size') or sha256(path) != entry.get('sha256'):
            raise ValueError(f'overlay manifest mismatch: {name}')
    if not required.issubset(seen):
        raise ValueError(f'required retail entries missing: {sorted(required - seen)}')
    return {'root': str(root), 'manifest': str(manifest_path),
            'manifest_sha256': sha256(manifest_path), 'checksums': str(checksum_path),
            'checksums_sha256': sha256(checksum_path), 'entries': len(entries),
            'provenance': provenance,
            'note': 'Manifest integrity is not original-media authentication.'}


def fixture(scenario: str) -> str:
    # Real frontend selects the private first slot and establishes bGamePlaying.
    # Move out of the introductory story map before its next scripted travel.
    # The long Willow gap is for wall-clock toast expiry, not replay time.
    second = '' if scenario == 'failure' else 'idle 6\npress F6\n'
    return ('tick 0.033333335\nidle 40\nmouse 145 161.25\npress LeftMouse\n'
            'idle 25\nmouse 522.5 161.25\npress LeftMouse\nidle 90\npress F8\n'
            f'idle 600\npress F5\n{second}idle 1000\n')


def run_process(command: list[str], env: dict[str, str], log: Path, timeout: int,
                captures: Path, save_dir: Path, failure: bool):
    started = time.monotonic()
    observations = []
    seen = set()
    setup = {'state': 'not-requested' if not failure else 'pending'}

    def observe():
        candidates = list(captures.glob('frame_*.png')) if captures.is_dir() else []
        candidates += [save_dir / 'Save0.usa', save_dir / 'Save9.usa',
                       save_dir / 'Save8.usa', save_dir / 'Save.tmp']
        for path in candidates:
            if path in seen or not path.is_file():
                continue
            seen.add(path)
            observations.append({'path': str(path), 'seconds_since_launch': time.monotonic() - started,
                                 'wall_time_ns': time.time_ns()})
        if log.is_file():
            text = log.read_text(encoding='utf-8', errors='replace')
            willow = re.search(r'^Load time .*Adv1Willow(?:\.unr)?(?:\?.*?)?: '
                               r'[-+\d.eE]+ seconds total,', text, re.MULTILINE | re.IGNORECASE)
            manual = 'Saving game...(before call) Filename: ' + str(save_dir / 'Save9.usa')
            for event, present in (('willow_load', willow is not None), ('manual_save', manual in text)):
                if present and event not in seen:
                    seen.add(event)
                    observations.append({'event': event, 'seconds_since_launch': time.monotonic() - started,
                                         'wall_time_ns': time.time_ns()})
            # After New Game resets its private slot, obstruct only its unused
            # Save9 target. Never replace a pre-existing filesystem artifact.
            if failure and setup['state'] == 'pending' and willow:
                if manual in text:
                    setup.update(state='too-late', reason='manual save already requested')
                elif save_dir.is_dir() and not save_dir.is_symlink():
                    try:
                        (save_dir / 'Save9.usa').mkdir()
                    except OSError as error:
                        setup.update(state='failed', reason=str(error))
                    else:
                        identity = (save_dir / 'Save9.usa').stat()
                        setup.update(state='installed', seconds_since_launch=time.monotonic() - started,
                                     wall_time_ns=time.time_ns(), device=identity.st_dev, inode=identity.st_ino)

    with log.open('wb') as output:
        try:
            process = replay.hp2_proc.popen_group(command, cwd=ROOT, env=env, stdin=subprocess.DEVNULL,
                                                  stdout=output, stderr=subprocess.STDOUT)
        except OSError as error:
            return None, False, str(error), time.monotonic() - started, observations, setup
        try:
            while process.poll() is None and time.monotonic() - started < timeout:
                observe()
                time.sleep(0.02)
            timed_out = process.poll() is None
            if timed_out:
                try:
                    replay.hp2_proc.killpg(process.pid, replay.hp2_proc.SIGTERM)
                except ProcessLookupError:
                    pass
                try:
                    process.wait(timeout=5)
                except subprocess.TimeoutExpired:
                    try:
                        replay.hp2_proc.killpg(process.pid, replay.hp2_proc.SIGKILL)
                    except ProcessLookupError:
                        pass
                    process.wait()
        finally:
            replay.hp2_proc.release_group(process.pid)
        observe()
        return process.returncode, timed_out, None, time.monotonic() - started, observations, setup


def main() -> int:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--engine-bin', required=True, type=Path)
    parser.add_argument('--data-root', required=True, type=Path)
    parser.add_argument('--artifact-dir', required=True, type=Path)
    parser.add_argument('--scenario', choices=('async', 'sync', 'failure'), required=True)
    parser.add_argument('--timeout', type=int, default=180)
    args = parser.parse_args()
    root = args.data_root.resolve(strict=True)
    engine = args.engine_bin.resolve(strict=True)
    artifacts = args.artifact_dir.resolve()
    if artifacts == root or artifacts.is_relative_to(root) or root.is_relative_to(artifacts):
        parser.error('artifact and retail data trees must be separate')
    if args.timeout <= 0:
        parser.error('timeout must be positive')
    artifacts.mkdir(parents=True, exist_ok=False)
    try:
        data = manifest_identity(root)
    except (ValueError, OSError, KeyError, json.JSONDecodeError) as error:
        (artifacts / 'report.json').write_text(json.dumps({'status': 'blocked', 'reason': str(error)}, indent=2) + '\n')
        print(f'blocked: {error}')
        return 3

    text = fixture(args.scenario)
    tick, frames = replay.parse_fixture(text)
    replay.validate_launch_safe_frames(frames)
    home = artifacts / 'home'
    # prepare_user_home has an opt-in inherited INI override. Explicitly exclude it.
    os.environ.pop('HP2_SMOKE_GAME_INI', None)
    user = replay.prepare_user_home(home, root, replay.compile_replay('Startup.unr', tick, frames), bindings=BINDINGS)
    ini = user / 'Game.ini'
    config = ini.read_text(encoding='utf-8')
    for section, key, value in [
        ('SDLDrv.SDLClient', 'WindowedViewportX', '800'),
        ('SDLDrv.SDLClient', 'WindowedViewportY', '600'),
        ('SDLDrv.SDLClient', 'StartupFullscreen', 'False'),
        ('SDLDrv.SDLClient', 'CaptureMouse', 'False'),
        ('SDLDrv.SDLClient', 'ShowFPS', 'False'),
        ('Display', 'NativeText', 'False'),
        ('Core.System', 'SavePath', str(user / 'Save')),
        ('Core.System', 'CachePath', str(user / 'Cache')),
    ]:
        config = stock.set_ini(config, section, key, value)
    ini.write_text(config, encoding='utf-8')
    save_dir = user / 'Save' / 'Slot0'
    target = save_dir / 'Save9.usa'
    for name in ('tmp', '.config', '.cache', '.local/share', '.local/state'):
        (home / name).mkdir(parents=True, exist_ok=True)
    captures = artifacts / 'frames'
    # Frequent, bounded full-frame captures span both saves and real-time expiry.
    indices = list(range(0, len(frames), 4))
    env = {
        'PATH': os.defpath, 'HOME': str(home), 'CFFIXED_USER_HOME': str(home),
        'TMPDIR': str(home / 'tmp') + os.sep, 'XDG_CONFIG_HOME': str(home / '.config'),
        'XDG_CACHE_HOME': str(home / '.cache'), 'XDG_DATA_HOME': str(home / '.local/share'),
        'XDG_STATE_HOME': str(home / '.local/state'), 'LANG': 'C', 'LC_ALL': 'C', 'TZ': 'UTC',
        'HP2_TEST_NAME': 'retail_save_notification_' + args.scenario,
        'HP2_ARTIFACT_DIR': str(artifacts), 'HP2_BACKGROUND': '1', 'HP2_HIGHDPI': '0',
        'HP2_SMOKE_FRONTEND': '1',
        'SDL_MAC_BACKGROUND_APP': '1', 'HP2_FRAME_TIMING': '1',
        'HP2_CAPTURE_FRAMES': str(captures),
        'HP2_CAPTURE_FRAME_INDICES': ','.join(map(str, indices)),
    }
    # Windows only (empty on POSIX): system variables a process needs and the
    # per-user directories (APPDATA, LOCALAPPDATA, TEMP, ...) inside the sandbox.
    env.update(replay.hp2_proc.windows_system_environment())
    env.update(replay.hp2_proc.isolated_profile_environment(home))
    if args.scenario in ('sync', 'failure'):
        env['HP2_SYNC_SAVE'] = '1'
    # Use the existing replay launch protocol, but not inherited HP2 flags.
    ticks = len(frames) + 20
    command = [str(engine), f'-datadir={root}', '-REPLAY=InputScriptSmoke', '-wgpu',
               '-window', '-nosound', f'-testticks={ticks}', '-log', f'-INI=\"{ini}\"']
    inputs = {'scenario': args.scenario, 'data': data, 'engine_bin': str(engine),
              'engine_sha256': sha256(engine), 'bindings': BINDINGS,
              'fixture_frames': len(frames), 'tick_delta': tick, 'ticks': ticks,
              'command': command, 'environment': env,
              'initial_game_ini_sha256': sha256(ini),
              'initial_user_ini_sha256': sha256(user / 'User.ini'),
              'replay_sha256': sha256(user / 'InputScriptSmoke.rep'),
              'failure_setup': ('create ' + str(target) + ' after Willow load') if args.scenario == 'failure' else None}
    (artifacts / 'fixture.txt').write_text(text, encoding='utf-8')
    (artifacts / 'inputs.json').write_text(json.dumps(inputs, indent=2) + '\n', encoding='utf-8')
    status, timed_out, error, duration, observations, setup = run_process(
        command, env, artifacts / 'run.log', args.timeout, captures, save_dir, args.scenario == 'failure')
    (artifacts / 'clock-observations.json').write_text(
        json.dumps(observations, indent=2) + '\n', encoding='utf-8')
    log = (artifacts / 'run.log').read_text(encoding='utf-8', errors='replace')
    markers = replay.game_test._failure_markers(log.encode(), ROOT, home)
    cut_errors = [line for line in log.splitlines() if 'CutError:' in line]
    loads = re.findall(r'^Load time (.+?): [-+\d.eE]+ seconds total,', log, re.MULTILINE)
    save_logs = [line for line in log.splitlines() if 'Saving game...(before call) Filename:' in line]
    paths = [save_dir / 'Save9.usa'] + ([] if args.scenario == 'failure' else [save_dir / 'Save8.usa'])
    saves = []
    for path in paths:
        if path.is_file():
            stat = path.stat()
            saves.append({'path': str(path), 'size': stat.st_size, 'sha256': sha256(path),
                          'mtime_ns': stat.st_mtime_ns})
    shots = []
    for index in indices:
        path = captures / f'frame_{index:06}.png'
        if path.is_file():
            try:
                dimensions = stock.png_dimensions(path)
                shots.append({'frame': index, 'path': str(path), 'mtime_ns': path.stat().st_mtime_ns,
                              'dimensions': dimensions})
            except (OSError, ValueError):
                pass
    problems = []
    if status != 0 or timed_out or error:
        problems.append(f'process failure: status={status}, timeout={timed_out}, error={error}')
    normalized_loads = [re.sub(r'\.unr$', '', name.split('?', 1)[0].replace('\\', '/').rsplit('/', 1)[-1],
                               flags=re.IGNORECASE).casefold() for name in loads]
    expected_loads = iter(('startup', 'privetdr', 'adv1willow'))
    wanted = next(expected_loads, None)
    for name in normalized_loads:
        if name == wanted:
            wanted = next(expected_loads, None)
    if replay.LOOP_MARKER not in log or wanted is not None:
        problems.append('main loop or ordered Startup -> PrivetDr -> Adv1Willow loads missing')
    willow_start = next((m.end() for m in re.finditer(
        r'^Load time .*Adv1Willow(?:\.unr)?(?:\?.*?)?: [-+\d.eE]+ seconds total,',
        log, re.MULTILINE | re.IGNORECASE)), None)
    willow_log = log[willow_start:] if willow_start is not None else ''
    fallen = re.findall(r'fell out of the world! SpottedJellyBean Adv1Willow\.SpottedJellyBean\d+',
                        willow_log, re.IGNORECASE)
    destroyed = re.findall(r'Destroying SpottedJellyBean Adv1Willow\.SpottedJellyBean\d+',
                           willow_log, re.IGNORECASE)
    if not fallen or not destroyed:
        problems.append('Willow fallen-bean cleanup evidence missing')
    if markers:
        problems.append('runtime failure markers found')
    if len(shots) != len(indices) or any(s['dimensions'] != (800, 600) for s in shots):
        problems.append('capture inventory incomplete or not 800x600')
    manual_paths = {str(save_dir / 'Save9.usa'), str(save_dir / 'Save8.usa')}
    observed_manual = [
        line.partition('Saving game...(before call) Filename: ')[2]
        for line in save_logs
        if line.partition('Saving game...(before call) Filename: ')[2] in manual_paths
    ]
    if observed_manual != [str(path) for path in paths]:
        problems.append(f'expected exactly ordered manual requests {[str(path) for path in paths]!r}; observed {observed_manual!r}')
    auto_path = save_dir / 'Save0.usa'
    auto_save = ({'path': str(auto_path), 'size': auto_path.stat().st_size,
                  'mtime_ns': auto_path.stat().st_mtime_ns, 'sha256': sha256(auto_path)}
                 if auto_path.is_file() else None)
    if not auto_save or not auto_save['size']:
        problems.append('initial private New Game Save0.usa missing')
    events = {row['event']: row for row in observations if 'event' in row}
    pre_manual = []
    if auto_save and 'willow_load' in events and 'manual_save' in events:
        earliest = max(auto_save['mtime_ns'] + 3_000_000_000,
                       events['willow_load']['wall_time_ns'])
        latest = events['manual_save']['wall_time_ns'] - 100_000_000
        pre_manual = [shot['path'] for shot in shots if earliest < shot['mtime_ns'] < latest]
    if not pre_manual:
        problems.append('no gameplay capture candidate after initial save expiry and before manual save')
    post_attempt = []
    if 'manual_save' in events:
        after_request = events['manual_save']['wall_time_ns'] + 100_000_000
        post_attempt = [shot['path'] for shot in shots if shot['mtime_ns'] > after_request]
    if not post_attempt:
        problems.append('no captured frames after the manual save attempt')
    if args.scenario == 'failure':
        same_target = False
        if target.is_dir() and not target.is_symlink() and setup['state'] == 'installed':
            current = target.stat()
            same_target = current.st_dev == setup['device'] and current.st_ino == setup['inode']
        if not same_target or (save_dir / 'Save.tmp').exists():
            problems.append('failure setup was not installed in time, changed, or temporary package remained')
        if ('manual_save' not in events or setup['state'] != 'installed'
                or setup['seconds_since_launch'] >= events['manual_save']['seconds_since_launch']):
            problems.append('Save9 attempt was not observed after installing the failure target')
    else:
        if len(saves) != len(paths) or any(row['size'] == 0 for row in saves):
            problems.append('both nonempty private save files were not committed')
        if len(saves) == 2 and shots:
            first, second = (row['mtime_ns'] for row in saves)
            if not 0 < second - first < 2_500_000_000:
                problems.append('save file timestamps do not provide a plausible in-lifetime refresh window')
            if not any(first < shot['mtime_ns'] < second for shot in shots):
                problems.append('no captured frame between the two save file timestamps')
        if saves and shots and (shots[-1]['mtime_ns'] - max(s['mtime_ns'] for s in saves)) < 3_000_000_000:
            problems.append('capture sequence does not span 3 real seconds after last save file mtime')
    report = {'status': 'fail' if problems else 'visual-review-required',
              'scenario': args.scenario, 'problems': problems,
              'process': {'status': status, 'timeout': timed_out, 'error': error,
                          'wall_duration_seconds': duration},
              'loads': loads, 'fallen_beans': fallen, 'destroyed_beans': destroyed,
              'save_commands': save_logs, 'manual_save_commands': observed_manual,
              'initial_save': auto_save, 'saves': saves,
              'failure_setup': setup, 'pre_manual_capture_candidates': pre_manual,
              'post_attempt_capture_candidates': post_attempt,
              'failure_markers': markers, 'unresolved_cut_errors': cut_errors, 'captures': shots,
              'clock_note': ('mtime_ns values use filesystem wall clock, not the toast monotonic clock; '
                             'save mtime precedes rename and is not a completion or waitpid timestamp. '
                             'The 20ms-polled monotonic observations record first file visibility, '
                             'not completed PNG writes or child reaping. Presented-frame indices are '
                             'not replay time; inspect clock-observations.json.'),
              'visual_review': ('Inspect pre_manual_capture_candidates for absence after the initial '
                                'save. For failure, inspect post_attempt_capture_candidates for continued '
                                'absence; otherwise confirm top-right Game Saved, placement, refresh and '
                                'eventual absence. Pictures alone do not prove waitpid order.')}
    (artifacts / 'report.json').write_text(json.dumps(report, indent=2) + '\n', encoding='utf-8')
    print(f"{report['status']}: {artifacts / 'report.json'}")
    return 1 if problems else 0


if __name__ == '__main__':
    raise SystemExit(main())
