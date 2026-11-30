#!/usr/bin/env python3
"""Witness current-build retail save/load and optional content-profile isolation."""
from __future__ import annotations

import argparse
import configparser
import json
import os
from pathlib import Path
import platform
import re
import shutil
import sys

REPO = Path(__file__).resolve().parents[1]
sys.path.insert(0, str(REPO / 'Build'))
import game_test
import InputScriptSmoke as smoke
from RetailSmokeInputs import sha256, verify_retail


def require(condition, message):
    if not condition:
        raise AssertionError(message)


def file_inventory(root):
    if not root.exists():
        return []
    return [{'path': str(path.relative_to(root)), 'size': path.stat().st_size,
             'sha256': sha256(path)}
            for path in sorted(root.rglob('*')) if path.is_file()]


def mod_descriptors(roots):
    result = []
    for root in roots:
        ini = configparser.ConfigParser(interpolation=None, inline_comment_prefixes=(';', '#'))
        with (root / 'mod.ini').open(encoding='utf-8-sig') as stream:
            ini.read_file(stream)
        header = next(name for name in ini.sections() if name.casefold() == 'mod')
        result.append((ini[header]['id'], ini[header]['version']))
    return sorted(result)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--engine-bin', type=Path, required=True)
    parser.add_argument('--data-root', type=Path, required=True)
    parser.add_argument('--inventory', type=Path, required=True)
    parser.add_argument('--artifact-dir', type=Path, required=True)
    parser.add_argument('--build-provenance', type=Path)
    parser.add_argument('--mod', type=Path, action='append', default=[])
    parser.add_argument('--check-profile-isolation', action='store_true')
    args = parser.parse_args()
    if args.check_profile_isolation and not args.mod:
        parser.error('--check-profile-isolation requires at least one --mod')

    exe = args.engine_bin.resolve()
    data = args.data_root.resolve()
    inventory = args.inventory.resolve()
    output = args.artifact_dir.resolve()
    mods = [path.resolve() for path in args.mod]
    # Neither an output inside an input nor an output containing an input is safe.
    protected = [data, exe, inventory] + mods
    if args.build_provenance:
        protected.append(args.build_provenance.resolve())
    for path in protected:
        if output == path or output in path.parents or path in output.parents:
            parser.error(f'--artifact-dir overlaps protected input: {path}')
    output.mkdir(parents=True, exist_ok=False)
    homes = output / 'homes'
    homes.mkdir()
    report = {'status': 'running', 'platform': f'{sys.platform}/{platform.machine()}',
              'engine': str(exe), 'data_root': str(data), 'inventory': str(inventory),
              'mods': [str(path) for path in mods], 'runs': []}

    def record():
        game_test._write_atomic(output / 'result.json',
                                (json.dumps(report, indent=2) + '\n').encode())

    def run_case(name, selected, fixture, *, seed=None, cold=False, foreign=None,
                 expect_missing=False, save_expected=False):
        facts = {'name': name, 'selected_mods': mod_descriptors(selected), 'passed': False}
        report['runs'].append(facts)
        record()
        try:
            case = output / name
            case.mkdir()
            artifacts = case / 'artifacts'
            artifacts.mkdir()
            ini = game_test.render_device_engine_ini(data, case / 'Engine.ini', 'wgpu')
            tick, frames = smoke.parse_fixture(fixture)
            smoke.validate_launch_safe_frames(frames)
            fixture_path = case / 'input.fixture'
            fixture_path.write_text(fixture)
            facts['input_sha256'] = sha256(fixture_path)
            replay = smoke.compile_replay('Adv1Willow.unr', tick, frames)
            command = game_test.build_launch_command(
                exe, data, str(foreign) if foreign else None, 'wgpu', len(frames) + 3,
                no_sound=True, ini_file=ini, replay_stem=None if foreign else smoke.REPLAY_STEM)
            # The legacy argument parser needs quotes within this single OS argument.
            command[command.index(f'-INI={ini}')] = f'-INI="{ini}"'
            command += [f'--mod={root}' for root in selected]
            if cold:
                command.append('-LOAD=9')
            if seed:
                facts['source_user_root'] = str(seed)
                facts['source_user_before'] = file_inventory(seed)

            def prepare(home):
                user = home / game_test._REPLAY_USER_DIRECTORY
                if seed:
                    shutil.copytree(seed, user)
                smoke.prepare_user_home(home, data, replay,
                                        bindings=('F5=SAVEGAME 9', 'F9=LOADGAME 9'))
                shutil.copyfile(ini, user / 'Game.ini')
                if foreign:
                    copied = user / foreign.relative_to(seed)
                    command[command.index(str(foreign))] = f'"{copied}"'
                    facts['foreign_request'] = str(copied)
                facts['user_root'] = str(user)
                facts['before_save_files'] = file_inventory(user / 'Save')
                facts['actual_command'] = list(command)
                record()

            result = game_test.run_command(
                command, repo_root=REPO, timeout_seconds=180, log_path=case / 'process.log',
                home_parent=homes, prepare_home=prepare,
                extra_env={'HP2_BACKGROUND': '1', 'HP2_ARTIFACT_DIR': str(artifacts),
                           'HP2_FRAME_TIMING': '0'})
            facts['process'] = result
            user = Path(facts['user_root'])
            facts['after_save_files'] = file_inventory(user / 'Save')
            if seed:
                facts['source_user_after'] = file_inventory(seed)
                require(facts['source_user_before'] == facts['source_user_after'],
                        name + ': source user files changed')
            text = (case / 'process.log').read_text(errors='replace')
            facts['completed_map_loads'] = re.findall(
                r'^Load time (.+): [-+\d.eE]+ seconds total,', text, re.MULTILINE)
            facts['saved_loads'] = [line for line in facts['completed_map_loads']
                if line.split('?', 1)[0].replace('\\', '/').rsplit('/', 1)[-1].casefold() == 'save9.usa']
            facts['save_markers'] = [line for line in text.splitlines()
                                     if 'saving game' in line.casefold()]
            profile = re.search(r'^<HP2_CONTENT_PROFILE> fingerprint=([0-9a-f]{64}) base_identity=([0-9a-f]{64})$', text, re.MULTILINE)
            require(profile is not None, name + ': no content identity witness')
            facts['fingerprint'], facts['base_identity'] = profile.groups()
            found_mods = re.findall(r'^<HP2_CONTENT_MOD> id=(\S+) version=(.*)$', text, re.MULTILINE)
            require(found_mods == facts['selected_mods'], name + ': selected mod report differs')
            active = user / 'Save'
            if selected:
                active = active / 'Profiles' / facts['fingerprint']
                content = configparser.ConfigParser(interpolation=None)
                content_path = active / 'content.ini'
                with content_path.open() as stream:
                    content.read_file(stream)
                facts['content_record'] = content_path.read_text()
                entry = content['Content']
                require(entry['fingerprint'] == facts['fingerprint'] and
                        entry['base_identity'] == facts['base_identity'],
                        name + ': content record identity mismatch')
                for index, (mod_id, version) in enumerate(facts['selected_mods']):
                    require(entry[f'mod_{index}_id'] == mod_id and
                            entry[f'mod_{index}_version_hex'] == version.encode().hex(),
                            name + ': content record mod mismatch')
            facts['active_save_root'] = str(active)
            require(not any(result.get(key) for key in
                    ('timed_out', 'launch_error', 'orphaned_process_group', 'cleanup_error')),
                    name + ': timeout, launch error, or process-group leak')
            before = {row['path']: row for row in facts['before_save_files']}
            after = {row['path']: row for row in facts['after_save_files']}
            if foreign or expect_missing:
                require(all(after.get(path) == row for path, row in before.items()),
                        name + ': existing save bytes changed')
            if foreign:
                require(result['exit_status'] != 0 and 'save context mismatch' in text.casefold(),
                        name + ': foreign context was not explicitly rejected')
                require(not facts['saved_loads'], name + ': foreign save completed loading')
                allowed = {str((active / 'content.ini').relative_to(user / 'Save'))} if selected else set()
                require(set(after) - set(before) <= allowed, name + ': rejected request created a save')
                normalized = text.replace('\\', '/')
                require(facts['foreign_request'] in normalized and str(active) in normalized,
                        name + ': context diagnostic omitted paths')
            elif expect_missing:
                require(result['passed'] and 'Entering main loop.' in text,
                        name + ': missing slot did not exit cleanly')
                require(not facts['saved_loads'] and not (active / 'Save9.usa').exists(),
                        name + ': foreign slot became visible')
                require(any('adv1willow' in line.casefold() for line in facts['completed_map_loads']),
                        name + ': missing slot did not start Adv1Willow')
            else:
                require(result['passed'] and 'Entering main loop.' in text,
                        name + ': process did not complete normally')
                require(facts['saved_loads'], name + ': no actual saved-package load witness')
                if not cold:
                    require(any('adv1willow' in line.casefold() for line in facts['completed_map_loads']),
                            name + ': Adv1Willow was not loaded')
                if save_expected:
                    require(facts['save_markers'], name + ': no save request witness')
                save = active / 'Save9.usa'
                require(save.is_file() and save.stat().st_size > 32, name + ': save is missing')
                with save.open('rb') as stream:
                    require(stream.read(4) == bytes.fromhex('c1832a9e'), name + ': invalid package header')
                facts['save9'] = {'path': str(save), 'size': save.stat().st_size, 'sha256': sha256(save)}
            facts['passed'] = True
            record()
            return facts
        except Exception as error:
            facts['error'] = f'{type(error).__name__}: {error}'
            record()
            raise

    error = None
    try:
        record()
        game_test._validate_native_executable(exe)
        report['engine_sha256'] = sha256(exe)
        if args.build_provenance:
            provenance = args.build_provenance.resolve()
            report['build_provenance'] = {'path': str(provenance), 'sha256': sha256(provenance)}
        report['mod_inputs'] = [{'root': str(root), 'files': file_inventory(root)} for root in mods]
        report['retail_before'] = verify_retail(data, inventory)
        for key in list(os.environ):
            if key.startswith('HP2_'):
                del os.environ[key]
        warm = 'tick 0.1\nidle 20\npress F5\nidle 50\npress F9\nidle 30\n'
        resave = 'tick 0.1\nidle 20\npress F5\nidle 50\n'
        idle = 'tick 0.1\nidle 20\n'
        contexts = {}
        selections = [('plain', [])] if not mods else [('mod', mods)]
        if args.check_profile_isolation:
            selections = [('plain', []), ('mod', mods)]
        for label, selected in selections:
            first = run_case(label + '-warm', selected, warm, save_expected=True)
            second = run_case(label + '-resave', selected, resave,
                              seed=Path(first['user_root']), cold=True, save_expected=True)
            third = run_case(label + '-cold', selected, idle,
                             seed=Path(second['user_root']), cold=True)
            require(len({row['fingerprint'] for row in (first, second, third)}) == 1,
                    label + ': relocation changed content identity')
            contexts[label] = third
        if args.check_profile_isolation:
            mod = contexts['mod']
            seed = Path(mod['user_root'])
            foreign = Path(mod['save9']['path'])
            run_case('plain-invisible', [], idle, seed=seed, cold=True, expect_missing=True)
            run_case('plain-foreign', [], idle, seed=seed, foreign=foreign)
            variant = output / 'variant'
            shutil.copytree(mods[0], variant)
            manifest = configparser.ConfigParser(interpolation=None, inline_comment_prefixes=(';', '#'))
            with (variant / 'mod.ini').open(encoding='utf-8-sig') as stream:
                manifest.read_file(stream)
            header = next(name for name in manifest.sections() if name.casefold() == 'mod')
            manifest[header]['version'] += '-changed'
            with (variant / 'mod.ini').open('w') as stream:
                manifest.write(stream)
            changed = [variant, *mods[1:]]
            missing = run_case('changed-invisible', changed, idle, seed=seed,
                               cold=True, expect_missing=True)
            require(missing['fingerprint'] != mod['fingerprint'], 'changed version reused namespace')
            run_case('changed-foreign', changed, idle, seed=seed, foreign=foreign)
        report['status'] = 'verified'
    except Exception as exc:
        error = f'{type(exc).__name__}: {exc}'
        report['status'] = 'failed'
        report['error'] = error
    finally:
        try:
            report['retail_after'] = verify_retail(data, inventory)
            require(report.get('retail_before') == report['retail_after'], 'retail metadata changed')
            after_mods = [{'root': str(root), 'files': file_inventory(root)} for root in mods]
            report['mod_inputs_after'] = after_mods
            require(report.get('mod_inputs') == after_mods, 'mod inputs changed')
            if 'engine_sha256' in report:
                require(sha256(exe) == report['engine_sha256'], 'engine binary changed during run')
        except Exception as exc:
            report['input_recheck_error'] = f'{type(exc).__name__}: {exc}'
            report['status'] = 'failed'
            if error is None:
                error = report['input_recheck_error']
                report['error'] = error
        record()
    if error:
        print(error, file=sys.stderr)
        return 1
    print(f"PASS: {len(report['runs'])} current-save scenarios")
    return 0


if __name__ == '__main__':
    raise SystemExit(main())
