#!/usr/bin/env python3
"""Capture the retail New Game intro with cinematic bars on, off, and after restart.

Captures are candidates for manual review, not proof that a particular frame
contains a subtitle or that the visual comparison succeeded.
"""
from __future__ import annotations

import argparse
import configparser
import json
import os
from pathlib import Path
import re
import shutil

import InputScriptSmoke as replay
from RetailStockSettingsSmoke import set_ini, sha256

ROOT = Path(__file__).resolve().parent.parent
FIXTURE = ('tick 0.033333335\nidle 30\nmouse 145 161.25\npress LeftMouse\n'
           'idle 20\nmouse 522.5 161.25\npress LeftMouse\nidle 700\n')
RESTART_FIXTURE = FIXTURE.replace('press LeftMouse\nidle 700',
                                  'press LeftMouse\nidle 20\nmouse 145 161.25\npress LeftMouse\nidle 700')
RESTART_DELAY = 23
CAPTURES = list(range(90, 721, 30))


def value(ini: Path) -> str | None:
    config = configparser.ConfigParser(strict=False, interpolation=None)
    config.read(ini, encoding='utf-8')
    return config.get('Display', 'CinematicBlackBars', fallback=None)


def main() -> int:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--engine-bin', type=Path, required=True)
    parser.add_argument('--data-root', type=Path, required=True)
    parser.add_argument('--artifact-dir', type=Path, required=True)
    args = parser.parse_args()
    engine, data = args.engine_bin.resolve(strict=True), args.data_root.resolve(strict=True)
    artifacts = args.artifact_dir.resolve()
    if artifacts == data or artifacts.is_relative_to(data) or data.is_relative_to(artifacts):
        parser.error('artifact and retail data trees must be separate')
    manifest_path = data / 'overlay-manifest.json'
    manifest = json.loads(manifest_path.read_text(encoding='utf-8'))
    provenance = manifest.get('provenance', {})
    if (provenance.get('prototype_asset_entry_count') != 0
            or provenance.get('prototype_template_input_count') != 0
            or provenance.get('asset_byte_sources') != ['retail']):
        parser.error('manifest does not establish retail-only inputs')
    if manifest.get('profile') != 'retail-only':
        parser.error('retail-only manifest required')
    entries = manifest.get('entries')
    if not isinstance(entries, list) or not entries:
        parser.error('manifest entries missing')
    artifacts.mkdir(parents=True, exist_ok=False)
    inventory, seen = [], set()
    for entry in entries:
        if entry.get('source') not in ('retail', 'generated'):
            parser.error(f'non-retail manifest source: {entry.get("source")!r}')
        relative = Path(entry['path'])
        target = (data / relative).resolve(strict=True)
        if relative.is_absolute() or '..' in relative.parts or not target.is_relative_to(data) or str(relative) in seen:
            parser.error(f'unsafe or duplicate manifest path: {relative}')
        seen.add(str(relative))
        actual = sha256(target)
        inventory.append({'path': str(relative), 'sha256': actual, 'size': target.stat().st_size,
                          'matches': actual == entry['sha256'].lower() and target.stat().st_size == entry['size']})
    (artifacts / 'inventory.json').write_text(json.dumps(inventory, indent=2) + '\n')
    if not all(row['matches'] for row in inventory):
        print('Retail manifest integrity mismatch; see inventory.json')
        return 3
    (artifacts / 'fixture.txt').write_text(FIXTURE)
    binary_hash = sha256(engine)
    report = {'binary': str(engine), 'binary_sha256': binary_hash, 'data_root': str(data),
              'manifest_sha256': sha256(manifest_path), 'profile': 'retail-only',
              'fixture_sha256': sha256(artifacts / 'fixture.txt'), 'capture_indices': CAPTURES,
              'limitations': ['Manifest integrity is not original-media authentication.',
                              'Capture indices are uncalibrated candidates; inspect full images for active bars and subtitles.',
                              'Visual equivalence and subtitle preservation require human review.'], 'runs': {}}
    # Do not pass inherited HP2 settings, data paths, or credentials to the child.
    os.environ.clear()
    os.environ.update(PATH='/usr/bin:/bin:/usr/sbin:/sbin', LANG='C', LC_ALL='C', TZ='UTC',
                      HP2_BACKGROUND='1', HP2_HIGHDPI='0', HP2_SMOKE_FRONTEND='1',
                      HP2_DETERMINISTIC_VERIFICATION='1',
                      HP2_ARTIFACT_DIR=str(artifacts), HP2_TEST_NAME='retail_cinematic_bars')
    failures = []
    for name, setting in [('default', None), ('off', 'False'), ('off-restart', None)]:
        phase = artifacts / name
        phase.mkdir()
        fixture = RESTART_FIXTURE if name == 'off-restart' else FIXTURE
        indices = [index + RESTART_DELAY for index in CAPTURES] if name == 'off-restart' else CAPTURES
        fixture_path = phase / 'fixture.txt'
        fixture_path.write_text(fixture)
        tick, frames = replay.parse_fixture(fixture)
        replay.validate_launch_safe_frames(frames)
        stream = replay.compile_replay('Startup.unr', tick, frames)
        home = artifacts / ('off-home' if name == 'off-restart' else name + '-home')
        if name != 'off-restart':
            user = replay.prepare_user_home(home, data, stream)
            # Normal startup selects HP.ini, not the replay helper's Game.ini.
            ini = user / 'HP.ini'
            (user / 'Game.ini').rename(ini)
            text = ini.read_text(encoding='utf-8')
            # Test the actual default, rather than an explicit True value.
            if setting is None:
                from RetailDisplayModeSmoke import remove_ini_value
                text = remove_ini_value(text, 'Display', 'CinematicBlackBars')
            else:
                text = set_ini(text, 'Display', 'CinematicBlackBars', setting)
            for section, key, item in [('SDLDrv.SDLClient', 'WindowedViewportX', '800'),
                                       ('SDLDrv.SDLClient', 'WindowedViewportY', '600'),
                                       ('SDLDrv.SDLClient', 'StartupFullscreen', 'False'),
                                       ('Core.System', 'SavePath', str(user / 'Save')),
                                       ('Core.System', 'CachePath', str(user / 'Cache'))]:
                text = set_ini(text, section, key, item)
            ini.write_text(text, encoding='utf-8')
        else:
            user = home / replay._USER_DIR_RELATIVE
            ini = user / 'HP.ini'
            (user / (replay.REPLAY_STEM + '.rep')).write_bytes(stream)
        for directory in (home / '.local/share', home / '.local/state'):
            directory.mkdir(parents=True, exist_ok=True)
        os.environ['XDG_DATA_HOME'] = str(home / '.local/share')
        os.environ['XDG_STATE_HOME'] = str(home / '.local/state')
        os.environ['HP2_CAPTURE_FRAMES'] = str(phase / 'frames')
        os.environ['HP2_CAPTURE_FRAME_INDICES'] = ','.join(map(str, indices))
        before = value(ini)
        shutil.copyfile(ini, phase / 'HP-before.ini')
        command = replay.build_launch_command(engine, data, len(frames) + 20)
        # Every phase uses the application's normal HOME configuration lookup.
        (phase / 'command.json').write_text(json.dumps(command, indent=2) + '\n')
        output, status, timed_out, error = replay._supervised_run(command, home=home, cwd=ROOT, timeout_seconds=180)
        (phase / 'run.log').write_bytes(output)
        shutil.copyfile(ini, phase / 'HP-after.ini')
        text = output.decode('utf-8', errors='replace')
        maps = re.findall(r'^Load time (.+?): [-+\d.eE]+ seconds total,', text, re.M)
        markers = replay.game_test._failure_markers(output, ROOT, home)
        cut_errors = [line for line in text.splitlines() if 'CutError' in line]
        shots = [phase / 'frames' / f'frame_{index:06}.png' for index in indices]
        missing = [str(p) for p in shots if not p.is_file() or not p.stat().st_size]
        issues = []
        if status != 0 or timed_out or error:
            issues.append(f'process status={status}, timeout={timed_out}, error={error}')
        if replay.LOOP_MARKER not in text:
            issues.append('main loop marker missing')
        if not any('privetdr.unr' in item.lower() for item in maps):
            issues.append('New Game did not complete PrivetDr map load')
        if markers:
            issues.append(f'failure markers={markers}')
        if missing:
            issues.append(f'missing captures: {missing}')
        if name == 'default' and before is not None:
            issues.append('default setting unexpectedly present before launch')
        if name in ('off', 'off-restart') and (before or '').lower() != 'false':
            issues.append(f'False preference missing before launch: {before!r}')
        if name in ('off', 'off-restart') and (value(ini) or '').lower() != 'false':
            issues.append('False preference not retained after launch')
        if sha256(engine) != binary_hash:
            issues.append('engine binary changed during run')
        result = {'home': str(home), 'before': before, 'after': value(ini), 'status': status,
                  'timed_out': timed_out, 'launch_error': error, 'map_loads': maps,
                  'system_ini': str(ini),
                  'fixture': str(fixture_path), 'fixture_sha256': sha256(fixture_path),
                  'replay_sha256': sha256(user / (replay.REPLAY_STEM + '.rep')),
                  'command': command, 'capture_indices': indices,
                  'failure_markers': markers, 'cut_error_diagnostics': cut_errors,
                  'captures': [str(p) for p in shots],
                  'before_sha256': sha256(phase / 'HP-before.ini'),
                  'after_sha256': sha256(phase / 'HP-after.ini'), 'issues': issues}
        report['runs'][name] = result
        failures.extend(f'{name}: {issue}' for issue in issues)
        (phase / 'result.json').write_text(json.dumps(result, indent=2) + '\n')
        if issues:
            break
    report['failures'] = failures
    report['status'] = 'fail' if failures else 'visual-review-required'
    (artifacts / 'report.json').write_text(json.dumps(report, indent=2) + '\n')
    print(json.dumps(report, indent=2))
    return 1 if failures else 0


if __name__ == '__main__':
    raise SystemExit(main())
