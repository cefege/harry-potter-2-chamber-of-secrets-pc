#!/usr/bin/env python3
"""Regress the retail Startup -> PrivetDr -> Flying Ford -> Willow travel crash."""
import argparse
import hashlib
import json
import os
import re
from pathlib import Path

import InputScriptSmoke as smoke


FIXTURE = """tick 0.033333335
idle 40
mouse 145 161.25
press LeftMouse
idle 25
mouse 522.5 161.25
press LeftMouse
idle 90
press F8
idle 90
press F9
idle 180
"""
BINDINGS = ('F8=open FlyingFordCutScene', 'F9=open Adv1Willow')
TRAVEL = ('PrivetDr', 'FlyingFordCutScene', 'Adv1Willow')


def sha256(path: Path) -> str:
    digest = hashlib.sha256()
    with path.open('rb') as stream:
        for chunk in iter(lambda: stream.read(1024 * 1024), b''):
            digest.update(chunk)
    return digest.hexdigest()


def map_name(name: str) -> str:
    name = name.split('?', 1)[0].replace('\\', '/').rsplit('/', 1)[-1]
    return re.sub(r'\.unr$', '', name, flags=re.IGNORECASE).casefold()


def main() -> int:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--engine-bin', type=Path, required=True)
    parser.add_argument('--data-root', type=Path, required=True)
    parser.add_argument('--artifact-dir', type=Path, required=True)
    args = parser.parse_args()
    root = args.data_root.resolve(strict=True)
    executable = args.engine_bin.resolve(strict=True)
    manifest_path = root / 'overlay-manifest.json'
    checksums_path = root / 'overlay-checksums.txt'
    manifest = json.loads(manifest_path.read_text(encoding='utf-8'))
    entries = manifest.get('entries')
    provenance = manifest.get('provenance', {})
    if (manifest.get('format') != 'hp2-retail-data-overlay'
            or manifest.get('profile') != 'retail-only'
            or not isinstance(entries, list) or not entries
            or provenance.get('prototype_asset_entry_count') != 0
            or provenance.get('prototype_template_input_count') != 0
            or any(entry.get('source') not in ('retail', 'generated') for entry in entries)
            or manifest.get('summary', {}).get('entry_count') != len(entries)):
        parser.error('a prepared retail-only manifest without prototype inputs is required')
    # The bootstrap verifies the overlay checksums; require its checksum index,
    # and independently bind the scenario's four map files to the manifest.
    index = {}
    for entry in entries:
        path = entry.get('path', '')
        key = path.casefold()
        if not path or key in index:
            parser.error('manifest contains an empty or duplicate entry path')
        index[key] = entry
    maps = {}
    for name in ('Startup', *TRAVEL):
        entry = index.get(f'maps/{name}.unr'.casefold())
        if not entry or entry.get('source') != 'retail':
            parser.error(f'retail map missing from manifest: {name}')
        relative = Path(entry['path'])
        if relative.is_absolute() or '..' in relative.parts:
            parser.error(f'unsafe manifest map path: {relative}')
        path = root / relative
        digest = sha256(path)
        if digest != entry.get('sha256') or path.stat().st_size != entry.get('size'):
            parser.error(f'manifest mismatch for {relative}')
        maps[name] = {'path': str(path), 'sha256': digest}
    checksums_hash = sha256(checksums_path)

    artifacts = args.artifact_dir.resolve()
    artifacts.mkdir(parents=True, exist_ok=False)
    fixture_path = artifacts / 'fixture.txt'
    fixture_path.write_text(FIXTURE, encoding='utf-8')
    frame_count = len(smoke.parse_fixture(FIXTURE)[1])
    ticks = frame_count + 20
    checkpoint = frame_count - 8
    inputs = {
        'profile': 'retail-only', 'retail_root': str(root),
        'manifest': str(manifest_path), 'manifest_sha256': sha256(manifest_path),
        'checksums': str(checksums_path), 'checksums_sha256': checksums_hash,
        'entry_count': len(entries), 'provenance': provenance, 'maps': maps,
        'engine_bin': str(executable), 'engine_sha256': sha256(executable),
        'bindings': list(BINDINGS), 'fixture_frames': frame_count,
        'ticks': ticks, 'willow_capture_index': checkpoint,
        'note': 'Retail-only overlay provenance is not original-media authentication.',
    }
    (artifacts / 'inputs.json').write_text(json.dumps(inputs, indent=2) + '\n', encoding='utf-8')
    os.environ.update(HP2_BACKGROUND='1', HP2_HIGHDPI='0', HP2_SMOKE_FRONTEND='1',
                      HP2_DETERMINISTIC_VERIFICATION='1', HP2_FRAME_TIMING='1',
                      HP2_ARTIFACT_DIR=str(artifacts),
                      HP2_CAPTURE_FRAMES=str(artifacts / 'frames'),
                      HP2_CAPTURE_FRAME_INDICES=str(checkpoint))
    os.environ.pop('HP2_SMOKE_GAME_INI', None)
    result = smoke.run_input_script_smoke(
        app=None, engine_bin=executable, data_root=root, artifact_dir=artifacts,
        fixture_path=fixture_path, selected_map='Startup', ticks=ticks,
        timeout_seconds=180, bindings=BINDINGS,
        expected_map_loads=(),
    )
    log_path = artifacts / 'replay-run.log'
    log = log_path.read_text(encoding='utf-8', errors='replace') if log_path.is_file() else ''
    loads = re.findall(r'^Load time (.+?): [-+\d.eE]+ seconds total,', log, re.MULTILINE)
    normalized = [map_name(name) for name in loads]
    expected = [map_name(name) for name in ('Startup', *TRAVEL)]
    position = 0
    for name in normalized:
        if position < len(expected) and name == expected[position]:
            position += 1
    timing = re.search(r'<HP2_PERF> tick n=(\d+)\b', log)
    observed_ticks = int(timing.group(1)) if timing else None
    # Both messages precede the exact cleanup fault in the retained LLDB run.
    willow_load = next((match.end() for match in re.finditer(
        r'^Load time (.+?): [-+\d.eE]+ seconds total,', log, re.MULTILINE)
        if map_name(match.group(1)) == 'adv1willow'), None)
    willow_log = log[willow_load:] if willow_load is not None else ''
    fell = re.findall(r'fell out of the world! SpottedJellyBean Adv1Willow\.SpottedJellyBean\d+', willow_log, re.IGNORECASE)
    destroyed = re.findall(r'Destroying SpottedJellyBean Adv1Willow\.SpottedJellyBean\d+', willow_log, re.IGNORECASE)
    capture = artifacts / 'frames' / f'frame_{checkpoint:06}.png'
    result['name'] = 'retail_travel_smoke'
    result['invariant'] = 'Survive retail New Game and real travel through Flying Ford to Willow, including fallen bean cleanup.'
    result['data'].update(profile='data-retail', retail_root=str(root),
                          manifest_sha256=inputs['manifest_sha256'], completed_map_loads=loads,
                          observed_ticks=observed_ticks, fallen_beans=fell, destroyed_beans=destroyed,
                          willow_capture=str(capture) if capture.is_file() else None)
    result['visual_review_required'] = True
    if result['status'] == 'pass':
        if position != len(expected):
            result.update(status='fail', reason_code='retail.travel_order',
                          exit_reason=f'Expected ordered completed map loads {expected!r}; observed {normalized!r}')
        elif observed_ticks != ticks:
            result.update(status='fail', reason_code='retail.tick_budget',
                          exit_reason=f'Expected {ticks} completed ticks, observed {observed_ticks!r}')
        elif not fell or not destroyed:
            result.update(status='fail', reason_code='retail.bean_cleanup_missing',
                          exit_reason='Willow fallen-bean and destruction log evidence was not observed')
    (artifacts / 'report.json').write_text(json.dumps(result, indent=2) + '\n', encoding='utf-8')
    print(json.dumps(result, indent=2))
    return 0 if result['status'] == 'pass' else 1


if __name__ == '__main__':
    raise SystemExit(main())
