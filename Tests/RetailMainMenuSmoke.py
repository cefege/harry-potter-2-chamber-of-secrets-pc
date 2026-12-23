#!/usr/bin/env python3
"""Exercise the installed in-game retail frontend without exposing a window."""
import argparse
import configparser
import itertools
import json
import os
import re
from pathlib import Path

import InputScriptSmoke as smoke
from RetailStockSettingsSmoke import read_value, set_ini


def main() -> int:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--engine-bin', type=Path, required=True)
    parser.add_argument('--data-root', type=Path, required=True)
    parser.add_argument('--artifact-dir', type=Path, required=True)
    parser.add_argument('--scenario', choices=('title', 'pause'), default='title',
                        help='title navigation, or start a private game and navigate pause options')
    parser.add_argument('--width', type=int, default=800)
    parser.add_argument('--height', type=int, default=600)
    parser.add_argument('--timeout', type=float, default=180,
                        help='wall-clock limit for this replay, in seconds')
    parser.add_argument('--allow-window', action='store_true',
                        help='exercise the native window rather than windowless rendering')
    args = parser.parse_args()
    background = not args.allow_window and os.environ.get('HP2_BACKGROUND', '1') != '0'
    try:
        from PIL import Image
    except ImportError:
        parser.error('Pillow is required for the frontend backdrop regression check')
    root = args.data_root.resolve(strict=True)
    manifest = json.loads((root / 'overlay-manifest.json').read_text())
    if manifest.get('profile') != 'retail-only':
        parser.error('only a prepared retail-only overlay is accepted')
    artifacts = args.artifact_dir.resolve()
    artifacts.mkdir(parents=True, exist_ok=False)
    def click(x, y, idle=20):
        return f'mouse {x} {y}\npress LeftMouse\nidle {idle}'
    back = click(116, 393)
    stages = [
        ('main', 'idle 30'),
        ('credits', click(116, 249, 30)),
        ('credits-return', 'press Escape\nidle 20'),
        ('options', click(116, 209)),
        ('display', click(116, 129, 30)),
        ('resolution-dropdown', click(538, 127)),
        ('resolution-scroll', 'press Down\n' * 16 + 'idle 20'),
        ('resolution-dismiss', 'press Escape\nidle 20'),
        ('cinematic-bars-off', click(473, 217 if background else 247)),
        ('display-return', 'press Escape\nidle 20'),
        ('graphics', click(116, 169, 30)),
        ('graphics-back', back),
        ('audio', click(116, 209, 30)),
        ('audio-return', 'press Escape\nidle 20'),
        ('gameplay', click(116, 249, 30)),
        ('gameplay-auto-jump-toggle', click(473, 154)),
        ('gameplay-auto-jump-restore', click(473, 154)),
        ('gameplay-return', 'press Escape\nidle 20'),
        ('input', click(116, 289, 30)),
        ('bindings', click(418, 307, 30)),
        ('bindings-return', 'press Escape\nidle 20'),
        ('bindings-again', click(418, 307, 30)),
        ('bindings-back', back),
        ('input-back', back),
        ('display-again', click(116, 129, 30)),
        ('display-again-return', 'press Escape\nidle 20'),
        ('main-escape', 'press Escape\nidle 20'),
        ('options-again', click(116, 209)),
        ('main-return', back),
        ('quit-confirm', click(116, 289)),
        ('quit-cancel', click(116, 169)),
        ('keyboard-options', 'press Down\npress Down\npress Down\npress Enter\nidle 20'),
        ('keyboard-display', 'press Down\npress Enter\nidle 20'),
        ('keyboard-return', 'press Escape\nidle 20\npress Escape\nidle 20'),
    ]
    if args.scenario == 'pause':
        stages = [
            ('main', 'idle 30'),
            ('new-game', click(116, 129)),
            ('game', click(418, 129, 300) + '\npress Enter\nidle 80'),
            ('pause', 'press Escape\nidle 80'),
            ('options', click(116, 165, 30)),
            ('display', click(116, 129, 30)),
            ('display-return', 'press Escape\nidle 20'),
            ('graphics', click(116, 169, 30)),
            ('graphics-return', back),
            ('audio', click(116, 209, 30)),
            ('audio-return', 'press Escape\nidle 20'),
            ('gameplay', click(116, 249, 30)),
            ('gameplay-auto-jump-toggle', click(473, 154)),
            ('gameplay-auto-jump-restore', click(473, 154)),
            ('gameplay-return', 'press Escape\nidle 20'),
            ('input', click(116, 289, 30)),
            ('bindings', click(418, 307, 30)),
            ('bindings-return', 'press Escape\nidle 20'),
            ('bindings-again', click(418, 307, 30)),
            ('bindings-back', back),
            ('input-return', back),
            ('options-again', 'idle 20'),
            ('pause-back', back),
            ('options-reopen', click(116, 165)),
            ('pause-return', 'press Escape\nidle 20'),
            ('resume', 'press Escape\nidle 40'),
        ]
    expanded = []
    for name, body in stages:
        expanded.append((name, body))
        if name == 'graphics':
            expanded.append(('mipmaps-off', click(473, 247)))
        if name in ('display', 'graphics'):
            expanded.extend([
                (f'{name}-more', click(556, 77)),
                (f'{name}-main', click(556, 77)),
            ])
        if name == 'graphics':
            expanded.append(('mipmaps-on', click(473, 247)))
    scale = min(args.width / 640, args.height / 480)
    offset_x = (args.width - 640 * scale) / 2
    offset_y = (args.height - 480 * scale) / 2
    def viewport_mouse(match):
        return f'mouse {offset_x + float(match[1]) * scale} {offset_y + float(match[2]) * scale}'
    stages = [(name, re.sub(r'mouse ([\d.]+) ([\d.]+)', viewport_mouse, body))
              for name, body in expanded]
    fixture = 'tick 0.033333335\n'
    checkpoints = {}
    for name, body in stages:
        fixture += f'# {name}\n{body}\n'
        # Stay inside the idle period, not the next replay event's boundary.
        checkpoints[name] = len(smoke.parse_fixture(fixture)[1]) - 8
    fixture_path = artifacts / 'fixture.txt'
    fixture_path.write_text(fixture)
    (artifacts / 'checkpoints.json').write_text(json.dumps(checkpoints, indent=2))
    os.environ.update(HP2_BACKGROUND='1' if background else '0', HP2_HIGHDPI='0', HP2_UI_DEBUG='1',
                      HP2_SMOKE_FRONTEND='1', HP2_DETERMINISTIC_VERIFICATION='1',
                      HP2_ARTIFACT_DIR=str(artifacts), HP2_CAPTURE_FRAMES=str(artifacts / 'frames'),
                      HP2_CAPTURE_FRAME_INDICES=','.join(map(str, checkpoints.values())))
    os.environ.pop('HP2_STOCK_MENUS', None)
    game_ini = artifacts / 'initial-game.ini'
    initial = (root / 'System' / 'Default.ini').read_text(encoding='utf-8')
    for section, key, value in [
        ('SDLDrv.SDLClient', 'WindowedViewportX', str(args.width)),
        ('SDLDrv.SDLClient', 'WindowedViewportY', str(args.height)),
        ('SDLDrv.SDLClient', 'StartupFullscreen', 'False'),
        ('WgpuDrv.WgpuRenderDevice', 'Mipmaps', 'True'),
    ]:
        initial = set_ini(initial, section, key, value)
    if args.scenario == 'title':
        initial = set_ini(initial, 'Display', 'CinematicBlackBars', 'True')
    game_ini.write_text(initial, encoding='utf-8')
    os.environ['HP2_SMOKE_GAME_INI'] = str(game_ini)
    result = smoke.run_input_script_smoke(
        app=None, engine_bin=args.engine_bin, data_root=root, artifact_dir=artifacts,
        fixture_path=fixture_path, selected_map='Startup',
        ticks=len(smoke.parse_fixture(fixture)[1]) + 20, timeout_seconds=args.timeout,
        expected_map_loads=('PrivetDr.unr',) if args.scenario == 'pause' else (),
    )
    log = (artifacts / 'replay-run.log').read_text(errors='replace')
    selected = [line.split('selected=', 1)[1].split()[0]
                for line in log.splitlines() if line.startswith('HP2_RETAIL_PAGE selected=')]
    pages = [page for page, _ in itertools.groupby(selected)]
    expected = ['FEMainPage', 'FECreditsPage', 'FEMainPage',
                'FESoundVideoPage', 'FEMainPage', 'FESoundVideoPage', 'FEMainPage',
                'FESoundVideoPage', 'FEMainPage', 'FESoundVideoPage', 'FEMainPage', 'FESoundVideoPage',
                'FEInputPage', 'FESoundVideoPage', 'FEInputPage', 'FESoundVideoPage', 'FEMainPage',
                'FESoundVideoPage', 'FEMainPage', 'FESoundVideoPage', 'FEMainPage']
    sections = [line.split('selected=', 1)[1].split()[0]
                for line in log.splitlines() if line.startswith('HP2_SETTINGS_SECTION selected=')]
    sections = [section for section, _ in itertools.groupby(sections)]
    expected_sections = ['Display', 'Graphics', 'Audio', 'Gameplay', 'Input', 'Display'] if args.scenario == 'title' else ['Display', 'Graphics', 'Audio', 'Gameplay', 'Input']
    hub_labels = ('HP2_RETAIL_HUB screen=Options labels=Display|Graphics|Audio|Gameplay|Input|Back'
                  if args.scenario == 'title' else
                  'HP2_RETAIL_PAUSE screen=Options labels=Display|Graphics|Audio|Gameplay|Input|Back playing=true')
    if hub_labels not in log.splitlines():
        result.update(status='fail', reason_code='retail.frontend_options_labels',
                      exit_reason='Options hub did not expose all six expected labels')
    if sections != expected_sections:
        result.update(status='fail', reason_code='retail.frontend_settings_sections',
                      exit_reason=f'Unexpected settings section flow: {sections!r}')
    if args.scenario == 'title' and pages != expected:
        result.update(status='fail', reason_code='retail.frontend_navigation',
                      exit_reason=f'Unexpected visible page flow: {pages!r}')
    if args.scenario == 'title':
        hub_screens = [line.split('screen=', 1)[1].split()[0]
                       for line in log.splitlines() if line.startswith('HP2_RETAIL_HUB screen=')]
        expected_hubs = ['Main', 'Options', 'Main', 'Options', 'Main', 'Quit', 'Main', 'Options', 'Main']
        result['data']['hub_screens'] = hub_screens
        if hub_screens != expected_hubs:
            result.update(status='fail', reason_code='retail.frontend_hub_flow',
                          exit_reason=f'Unexpected hub and quit-cancel flow: {hub_screens!r}')
        if any(line.startswith(('HPMessageBox Setup', 'HP2_UI_PAINT HPMessageBox '))
               for line in log.splitlines()):
            result.update(status='fail', reason_code='retail.frontend_unexpected_modal',
                          exit_reason='A stock message box appeared during title navigation')
        ini_paths = [
            home / smoke.game_test._REPLAY_USER_DIRECTORY / 'Game.ini'
            for home in artifacts.glob('home-*')
            if (home / smoke.game_test._REPLAY_USER_DIRECTORY / 'Game.ini').is_file()
        ]
        try:
            cinematic = read_value(ini_paths[0], 'Display', 'CinematicBlackBars') if len(ini_paths) == 1 else ''
        except (OSError, configparser.Error):
            cinematic = ''
        result['data']['cinematic_black_bars'] = cinematic
        clicked = any(line.startswith('HP2_UI_EXEC extra 14 0 ') for line in log.splitlines())
        if not clicked or cinematic.casefold() != 'false':
            result.update(status='fail', reason_code='retail.cinematic_checkbox',
                          exit_reason=f'Cinematic checkbox click/persistence missing: clicked={clicked}, value={cinematic!r}')
    if args.scenario == 'pause':
        transitions = [line for line in log.splitlines() if line.startswith('HP2_RETAIL_PAUSE ')]
        expected_transitions = [
            hub_labels,
            'HP2_RETAIL_PAUSE destination=FESoundVideoPage playing=true',
            'HP2_RETAIL_PAUSE destination=FESoundVideoPage playing=true',
            'HP2_RETAIL_PAUSE destination=FESoundVideoPage playing=true',
            'HP2_RETAIL_PAUSE destination=FESoundVideoPage playing=true',
            'HP2_RETAIL_PAUSE destination=FESoundVideoPage playing=true',
            'HP2_RETAIL_PAUSE screen=Pause playing=true',
            hub_labels,
            'HP2_RETAIL_PAUSE screen=Pause playing=true',
        ]
        if transitions != expected_transitions:
            result.update(status='fail', reason_code='retail.pause_navigation',
                          exit_reason=f'Unexpected pause flow: {transitions!r}')
        pause_end = log.rfind('HP2_RETAIL_PAUSE screen=Pause playing=true')
        if pause_end < 0 or 'HP2_RETAIL_BOOK closed playing=true' not in log[pause_end:]:
            result.update(status='fail', reason_code='retail.pause_resume',
                          exit_reason='Gameplay book did not close after returning to pause')
        binding_flow = ['FESoundVideoPage', 'FEInputPage', 'FESoundVideoPage',
                        'FEInputPage', 'FESoundVideoPage']
        if not any(pages[i:i + len(binding_flow)] == binding_flow
                   for i in range(len(pages) - len(binding_flow) + 1)):
            result.update(status='fail', reason_code='retail.pause_bindings',
                          exit_reason=f'Keybindings did not return to Input twice: {pages!r}')
        pause_start = log.find(hub_labels)
        if pause_start >= 0 and any('playing=false' in line for line in log[pause_start:].splitlines()
                                    if line.startswith('HP2_RETAIL_PAGE selected=')):
            result.update(status='fail', reason_code='retail.pause_playing',
                          exit_reason='A page transition left gameplay during the pause scenario')
        if pause_start >= 0 and any(line.startswith('Load time ') for line in log[pause_start:].splitlines()):
            result.update(status='fail', reason_code='retail.pause_unexpected_travel',
                          exit_reason='A map loaded after opening gameplay Options')
    missing = [name for name, frame in checkpoints.items()
               if not (artifacts / 'frames' / f'frame_{frame:06}.png').is_file()]
    if missing:
        result.update(status='fail', reason_code='retail.frontend_capture_missing',
                      exit_reason=f'Missing visual checkpoints: {missing!r}')
    if not missing and args.scenario == 'title':
        with Image.open(artifacts / 'frames' / f'frame_{checkpoints["main"]:06}.png') as image:
            title = image.convert('RGB')
        with Image.open(artifacts / 'frames' / f'frame_{checkpoints["credits"]:06}.png') as image:
            credits = image.convert('RGB')
        # Outside either page's controls/text, Credits must retain the opaque
        # title backdrop rather than reveal the underlying staging world.
        width, height = title.size
        margin = (0, height // 4, width // 25, 3 * height // 4)
        same_backdrop = title.size == credits.size and title.crop(margin).tobytes() == credits.crop(margin).tobytes()
        result['data']['title_background_matches'] = same_backdrop
        if not same_backdrop:
            result.update(status='fail', reason_code='retail.frontend_backdrop',
                          exit_reason='Credits exposed a different background from the title menu')
    # The generic runner classifies roots by path spelling; this entry point
    # requires a retail manifest and never substitutes prototype data.
    result['data'].update(profile='data-retail', retail_root=str(root),
                          manifest_profile=manifest['profile'], page_flow=pages,
                          settings_sections=sections)
    result['visual_review_required'] = True
    (artifacts / 'report.json').write_text(json.dumps(result, indent=2) + '\n')
    print(json.dumps(result, indent=2))
    return 0 if result['status'] == 'pass' else 1


if __name__ == '__main__':
    raise SystemExit(main())
