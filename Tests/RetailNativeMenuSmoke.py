#!/usr/bin/env python3
"""Exercise the retail title menu with macOS events and desktop captures.

Example: python3 Tests/RetailNativeMenuSmoke.py --app /Applications/HarryPotter2.app
  --data-root '/path/to/Data/Retail' --inventory /path/to/retail-inventory.json
  --artifact-dir /path/to/artifact-parent

Alternatively supply --engine-bin instead of --app. --game-ini copies an existing
Game.ini into the private home; --width/--height override its windowed size and
--high-dpi 0|1 explicitly selects a DPI mode. Without those switches the runtime's
normal settings and DPI behavior are retained. Requires Pillow and a logged-in
macOS desktop. Default --event-source coregraphics requires Accessibility,
event-posting and Screen Recording permission; events are posted to the child PID.
--event-source cocoa compiles a test-only injected dylib, posts NSEvents inside
the child, and captures its own window; it is not evidence of cross-process or
physical input delivery, or of desktop-wide capture permission.
Exit 3 means blocked, 1 means failed, 0 means passed. No replay, deterministic
verification, save slot selection, or personal settings are used.

Each invocation creates a new run-* directory under the artifact parent, containing
the isolated home, runtime log, report.json, and PNGs for each transition
(WindowServer capture in coregraphics mode,
own-application capture in cocoa mode). Each transition requires fresh
page/section telemetry, a real subsequent renderer presentation and a visible
image change. A positive renderer presentation count on clean exit is required.
Captures still require visual review; inventory verification is integrity checking,
not authentication of original media.
"""
from __future__ import annotations

import argparse
import ctypes
import ctypes.util
import json
import os
from pathlib import Path
import plistlib
import re
import subprocess
import sys
import tempfile
import time

import InputScriptSmoke as smoke
from RetailSmokeInputs import sha256, verify_retail
from RetailStockSettingsSmoke import set_ini

game_test = smoke.game_test
ROOT = Path(__file__).resolve().parent.parent


class Blocked(Exception):
    pass


class Failure(Exception):
    pass


class Point(ctypes.Structure):
    _fields_ = [('x', ctypes.c_double), ('y', ctypes.c_double)]


class Size(ctypes.Structure):
    _fields_ = [('width', ctypes.c_double), ('height', ctypes.c_double)]


class Rect(ctypes.Structure):
    _fields_ = [('origin', Point), ('size', Size)]


def bind(lib, name, result, *args):
    function = getattr(lib, name)
    function.restype, function.argtypes = result, list(args)
    return function


def desktop_session():
    cg = ctypes.CDLL('/System/Library/Frameworks/CoreGraphics.framework/CoreGraphics')
    cf = ctypes.CDLL('/System/Library/Frameworks/CoreFoundation.framework/CoreFoundation')
    pointer = ctypes.c_void_p
    release = bind(cf, 'CFRelease', None, pointer)
    session = bind(cg, 'CGSessionCopyCurrentDictionary', pointer)()
    if not session:
        raise Blocked('macOS desktop session is unavailable')
    try:
        xml = bind(cf, 'CFPropertyListCreateXMLData', pointer, pointer, pointer)(None, session)
        if not xml:
            raise Blocked('macOS desktop session is unavailable')
        try:
            length = bind(cf, 'CFDataGetLength', ctypes.c_long, pointer)(xml)
            data = bind(cf, 'CFDataGetBytePtr', ctypes.POINTER(ctypes.c_ubyte), pointer)(xml)
            values = plistlib.loads(ctypes.string_at(data, length))
        finally:
            release(xml)
    finally:
        release(session)
    return {key: values[key] for key in (
        'CGSSessionScreenIsLocked', 'kCGSessionLoginDoneKey', 'kCGSessionOnConsoleKey',
    ) if key in values}


class NativeDesktop:
    def __init__(self, event_source):
        if sys.platform != 'darwin':
            raise Blocked('Native pointer smoke requires a logged-in macOS desktop')
        cg = ctypes.CDLL('/System/Library/Frameworks/CoreGraphics.framework/CoreGraphics')
        cf = ctypes.CDLL('/System/Library/Frameworks/CoreFoundation.framework/CoreFoundation')
        ax = ctypes.CDLL('/System/Library/Frameworks/ApplicationServices.framework/ApplicationServices')
        self.appkit = ctypes.CDLL('/System/Library/Frameworks/AppKit.framework/AppKit')
        objc = ctypes.CDLL(ctypes.util.find_library('objc'))
        if event_source == 'coregraphics':
            if not bind(ax, 'AXIsProcessTrusted', ctypes.c_bool)():
                raise Blocked('Accessibility permission is required for the invoking Python/terminal in System Settings > Privacy & Security > Accessibility')
            if not bind(cg, 'CGPreflightPostEventAccess', ctypes.c_bool)():
                raise Blocked('macOS event posting permission is required for the invoking Python/terminal (Accessibility)')
        if not bind(cg, 'CGPreflightScreenCaptureAccess', ctypes.c_bool)():
            raise Blocked('Screen Recording permission is required for the invoking Python/terminal')
        p = ctypes.c_void_p
        self.release = bind(cf, 'CFRelease', None, p)
        self.window_list = bind(cg, 'CGWindowListCopyWindowInfo', p, ctypes.c_uint32, ctypes.c_uint32)
        self.xml = bind(cf, 'CFPropertyListCreateXMLData', p, p, p)
        self.length = bind(cf, 'CFDataGetLength', ctypes.c_long, p)
        self.bytes = bind(cf, 'CFDataGetBytePtr', ctypes.POINTER(ctypes.c_ubyte), p)
        self.mouse = bind(cg, 'CGEventCreateMouseEvent', p, p, ctypes.c_uint32, Point, ctypes.c_uint32)
        self.post = bind(cg, 'CGEventPostToPid', None, ctypes.c_int, p)
        self.cls = bind(objc, 'objc_getClass', p, ctypes.c_char_p)(b'NSWindow')
        self.selector = bind(objc, 'sel_registerName', p, ctypes.c_char_p)(b'contentRectForFrameRect:styleMask:')
        self.content_rect = bind(objc, 'objc_msgSend', Rect, p, p, Rect, ctypes.c_ulong)

    def window(self, pid):
        info = self.window_list(1, 0)  # on-screen windows only
        if not info:
            raise Failure('WindowServer did not return its window list')
        try:
            data = self.xml(None, info)
            if not data:
                raise Failure('cannot decode WindowServer window list')
            try:
                rows = plistlib.loads(ctypes.string_at(self.bytes(data), self.length(data)))
            finally:
                self.release(data)
        finally:
            self.release(info)
        windows = [r for r in rows if r.get('kCGWindowOwnerPID') == pid
                   and r.get('kCGWindowLayer') == 0 and r.get('kCGWindowAlpha', 0) > 0
                   and r.get('kCGWindowBounds', {}).get('Width', 0) >= 320
                   and r.get('kCGWindowBounds', {}).get('Height', 0) >= 240]
        if len(windows) != 1:
            return None
        row = windows[0]
        b = row['kCGWindowBounds']
        frame = Rect(Point(0, 0), Size(b['Width'], b['Height']))
        # winit's normal decorated window uses NSWindowStyleMaskTitled. Cocoa
        # computes the actual system titlebar, rather than assuming 22 pixels.
        content = self.content_rect(self.cls, self.selector, frame, 1)
        title = frame.size.height - content.size.height
        if not 0 <= title < 100 or content.size.width <= 0 or content.size.height <= 0:
            raise Failure('invalid Cocoa window content geometry')
        return row['kCGWindowNumber'], (b['X'], b['Y'] + title, content.size.width, content.size.height)

    def click(self, pid, geometry, x, y, before_up):
        left, top, width, height = geometry
        scale = min(width / 640, height / 480)
        point = Point(left + (width - 640 * scale) / 2 + x * scale,
                      top + (height - 480 * scale) / 2 + y * scale)
        for event_type in (5, 1, 2):  # move, left down, left up
            if event_type == 2:
                before_up()
            event = self.mouse(None, event_type, point, 0)
            if not event:
                raise Failure('CoreGraphics could not create mouse event')
            try:
                self.post(pid, event)
            finally:
                self.release(event)
            time.sleep(0.08)
        return [point.x, point.y]


def main():
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    source = parser.add_mutually_exclusive_group(required=True)
    source.add_argument('--app', type=Path)
    source.add_argument('--engine-bin', type=Path)
    parser.add_argument('--data-root', type=Path, required=True)
    parser.add_argument('--inventory', type=Path, required=True)
    parser.add_argument('--artifact-dir', type=Path, required=True)
    parser.add_argument('--game-ini', type=Path)
    parser.add_argument('--width', type=int)
    parser.add_argument('--height', type=int)
    parser.add_argument('--high-dpi', choices=('0', '1'))
    parser.add_argument('--event-source', choices=('coregraphics', 'cocoa'), default='coregraphics')
    parser.add_argument('--timeout', type=float, default=180)
    args = parser.parse_args()
    if (args.width is None) != (args.height is None) or (args.width is not None and min(args.width, args.height) < 320):
        parser.error('--width and --height must be supplied together and be at least 320')
    if not 0 < args.timeout <= 3600:
        parser.error('--timeout must be positive and at most 3600 seconds')
    parent = args.artifact_dir.resolve()
    parent.mkdir(parents=True, exist_ok=True)
    artifacts = Path(tempfile.mkdtemp(prefix='run-', dir=parent))
    report = {'status': 'fail', 'steps': [], 'visual_review_required': True,
              'artifact_dir': str(artifacts), 'event_source': args.event_source,
              'capture_source': 'window-server' if args.event_source == 'coregraphics' else 'own-application-window'}
    report['input_method'] = ('CoreGraphics CGEventPostToPid' if args.event_source == 'coregraphics'
                              else 'AppKit NSApplication postEvent (move, down, up)')
    report['input_phase_delay_seconds'] = 0.08 if args.event_source == 'coregraphics' else 0.1
    process = None
    log = artifacts / 'runtime.log'
    deadline = time.monotonic() + args.timeout
    try:
        if sys.platform != 'darwin':
            raise Blocked('Native pointer smoke requires a logged-in macOS desktop')
        report['desktop_session'] = desktop_session()
        if report['desktop_session'].get('CGSSessionScreenIsLocked') is True:
            raise Blocked('Unlock macOS desktop before native menu qualification')
        if (report['desktop_session'].get('kCGSessionLoginDoneKey') is False or
                report['desktop_session'].get('kCGSessionOnConsoleKey') is False):
            raise Blocked('macOS desktop session is not logged in on the active console')
        try:
            from PIL import Image, ImageChops, ImageStat
        except ImportError as error:
            raise Blocked('Pillow is required for desktop image assertions') from error
        desktop = NativeDesktop(args.event_source) if args.event_source == 'coregraphics' else None
        root = args.data_root.resolve(strict=True)
        report['retail'] = verify_retail(root, args.inventory.resolve(strict=True))
        executable = game_test._bundle_executable((args.app or args.engine_bin).resolve(strict=True))
        game_test._validate_native_executable(executable)
        report['executable'] = str(executable)
        report['executable_sha256'] = sha256(executable)
        home = artifacts / 'home'
        user = home / game_test._REPLAY_USER_DIRECTORY
        user.mkdir(parents=True)
        initial = (args.game_ini or root / 'System' / 'Default.ini').read_text(encoding='utf-8')
        if args.width is not None:
            for key, value in (('WindowedViewportX', args.width), ('WindowedViewportY', args.height)):
                initial = set_ini(initial, 'SDLDrv.SDLClient', key, str(value))
        initial = set_ini(initial, 'SDLDrv.SDLClient', 'StartupFullscreen', 'False')
        ini = user / 'Game.ini'
        ini.write_text(initial, encoding='utf-8')
        (user / 'User.ini').write_bytes((root / 'System' / 'DefUser.ini').read_bytes())
        env = game_test._isolated_environment(home)
        for key in list(env):
            if key.startswith('HP2_'):
                del env[key]
        env.update(HP2_BACKGROUND='0', HP2_UI_DEBUG='1', HP2_ARTIFACT_DIR=str(artifacts))
        # The filtered capture hook emits its frame trace without GPU readbacks.
        # Pacing records, flushed at exit, independently prove real presents.
        env.update(HP2_CAPTURE_FRAMES=str(artifacts / 'frame-trace'),
                   HP2_CAPTURE_FRAME_INDICES='4294967295',
                   HP2_RON_RENDER_TRACE='1', HP2_NATIVE_PACING='1')
        env.pop('DYLD_INSERT_LIBRARIES', None)
        command_file = artifacts / 'native-input-command'
        if args.event_source == 'cocoa':
            helper = ROOT / 'Tests' / 'NativeMenuInput.rs'
            dylib = artifacts / 'NativeMenuInput.dylib'
            compiler = subprocess.run(['rustc', '--version', '--verbose'], cwd=ROOT,
                                      capture_output=True, text=True, check=True,
                                      timeout=max(0.1, deadline - time.monotonic()))
            report['rustc'] = compiler.stdout.strip()
            report['helper_sha256'] = sha256(helper)
            build = subprocess.run(['rustc', '--edition=2021', '--crate-type=cdylib',
                                    str(helper), '-o', str(dylib)], cwd=ROOT,
                                   capture_output=True, text=True,
                                   timeout=max(0.1, deadline - time.monotonic()))
            (artifacts / 'helper-build.log').write_text(build.stdout + build.stderr)
            if build.returncode:
                raise Failure(f'Cocoa input helper compilation failed: {build.returncode}')
            report['helper_dylib_sha256'] = sha256(dylib)
            env['DYLD_INSERT_LIBRARIES'] = str(dylib)
            env['HP2_NATIVE_INPUT_COMMAND'] = str(command_file)
        if args.high_dpi is not None:
            env['HP2_HIGHDPI'] = args.high_dpi
        command = [str(executable), f'-datadir={root}', '-window', '-log', f'-INI="{ini}"']
        report['command'] = command
        report['environment'] = {key: env[key] for key in (
            'HOME', 'CFFIXED_USER_HOME', 'TMPDIR', 'XDG_CONFIG_HOME', 'XDG_CACHE_HOME',
            'XDG_DATA_HOME', 'HP2_BACKGROUND', 'HP2_UI_DEBUG', 'HP2_ARTIFACT_DIR',
            'HP2_HIGHDPI', 'HP2_NATIVE_INPUT_COMMAND', 'DYLD_INSERT_LIBRARIES',
            'HP2_CAPTURE_FRAMES', 'HP2_CAPTURE_FRAME_INDICES', 'HP2_RON_RENDER_TRACE',
            'HP2_NATIVE_PACING',
        ) if key in env}
        with log.open('wb') as stream:
            process = smoke.hp2_proc.popen_group(command, cwd=str(ROOT), env=env,
                                                   stdin=subprocess.DEVNULL, stdout=stream, stderr=subprocess.STDOUT)
            report['pid'] = process.pid
            (artifacts / 'launch.json').write_text(json.dumps({
                'command': command, 'cwd': str(ROOT), 'environment': report['environment'],
                'pid': process.pid, 'process_group': process.pid,
            }, indent=2) + '\n')

            def check_alive():
                if time.monotonic() >= deadline:
                    raise Failure('overall timeout expired')
                if process.poll() is not None:
                    raise Failure(f'game exited unexpectedly: {process.returncode}')

            def text():
                return log.read_text(encoding='utf-8', errors='replace')

            def wait_for(predicate, description, seconds=20):
                until = min(deadline, time.monotonic() + seconds)
                while time.monotonic() < until:
                    check_alive()
                    result = predicate()
                    if result:
                        return result
                    time.sleep(0.1)
                raise Failure(f'timed out waiting for {description}')

            window = wait_for(lambda: desktop.window(process.pid), 'test child window') if desktop else None
            wait_for(lambda: 'HP2_RETAIL_HUB screen=Main ' in text(), 'main menu')
            sequence = 0

            def helper_command(kind, argument):
                nonlocal sequence
                sequence += 1
                before = len(text())
                temporary = command_file.with_suffix('.tmp')
                temporary.write_text(f'{sequence} {kind} {argument}\n')
                os.replace(temporary, command_file)
                prefix = {'capture': 'HP2_NATIVE_CAPTURE', 'move': 'HP2_NATIVE_INPUT',
                          'down': 'HP2_NATIVE_INPUT', 'up': 'HP2_NATIVE_INPUT',
                          'focus': 'HP2_NATIVE_FOCUS', 'visible': 'HP2_NATIVE_VISIBLE'}[kind]
                marker = f'{prefix} id={sequence} '
                def acknowledged():
                    output = text()[before:]
                    error = re.search(r'HP2_NATIVE_INPUT_ERROR ([^\r\n]+)', output)
                    if error:
                        if kind in ('capture', 'visible') or 'desktop window unavailable' in error.group(1):
                            raise Blocked(f'desktop window or capture unavailable: {error.group(1)}')
                        raise Failure(f'Cocoa input helper: {error.group(1)}')
                    return next((line for line in output.splitlines() if marker in line), None)
                return wait_for(acknowledged, f'Cocoa {kind} acknowledgement {sequence}')

            def capture(name):
                check_alive()
                path = artifacts / f'{name}.png'
                if desktop:
                    current = desktop.window(process.pid)
                    if not current or current[0] != window[0]:
                        raise Failure('test child window disappeared or changed identity')
                    remaining = deadline - time.monotonic()
                    result = subprocess.run(['/usr/sbin/screencapture', '-x', '-l', str(window[0]), str(path)],
                                            capture_output=True, timeout=max(0.1, remaining))
                    if result.returncode or not path.is_file():
                        raise Blocked('window capture failed; grant Screen Recording permission: ' + result.stderr.decode(errors='replace'))
                    geometry = current[1]
                else:
                    geometry = helper_command('capture', str(path))
                    if not path.is_file():
                        raise Blocked('own-window capture did not create an image')
                with Image.open(path) as image:
                    image.load()
                    if image.width < 320 or image.height < 240:
                        raise Failure('window capture has invalid dimensions')
                    image = image.convert('RGB').resize((320, 240))
                    if max(channel[1] for channel in image.getextrema()) <= 2:
                        raise Failure(f'{name}: window capture is black')
                    return image, geometry

            def ensure_visible():
                if not desktop:
                    return helper_command('visible', 'window')
                if not desktop.window(process.pid):
                    raise Blocked('test child window is not visible on the desktop')

            def presentation_barrier(name):
                ensure_visible()
                before = len(text())
                pattern = r'ron_render stage=capture_presented presented_index=(\d+)'
                try:
                    frames = wait_for(lambda: re.findall(pattern, text()[before:]) or None,
                                      f'{name}: post-transition renderer frame')
                    first = int(frames[-1])
                    wait_for(lambda: any(int(n) > first for n in re.findall(pattern, text()[before:])),
                             f'{name}: subsequent renderer frame')
                except Failure:
                    ensure_visible()
                    raise
                ensure_visible()

            if not desktop:
                helper_command('focus', 'window')
                # Cocoa activation is asynchronous: poll a bounded interval before
                # treating an inactive/occluded window as a blocked desktop.
                activation_deadline = time.monotonic() + 5
                while True:
                    try:
                        ensure_visible()
                        break
                    except Blocked:
                        if time.monotonic() >= activation_deadline:
                            raise
                        time.sleep(0.25)
            presentation_barrier('main')
            previous, _ = capture('00-main')
            index = 0

            def inject(x, y):
                before_up = None
                def mark_up():
                    nonlocal before_up
                    before_up = len(text())
                if desktop:
                    current = desktop.window(process.pid)
                    if not current or current[0] != window[0]:
                        raise Failure('test child window is unavailable')
                    point = desktop.click(process.pid, current[1], x, y, mark_up)
                else:
                    point = []
                    for phase in ('move', 'down', 'up'):
                        if phase == 'up':
                            mark_up()
                        point.append(helper_command(phase, f'{x} {y}'))
                        if phase != 'up':
                            time.sleep(0.1)
                return point, before_up

            def click(name, x, y, marker=None):
                nonlocal previous, index
                point, before = inject(x, y)
                if marker:
                    try:
                        wait_for(lambda: marker in text()[before:], f'{name}: {marker}')
                    except Failure:
                        ensure_visible()
                        raise
                marker_observed_ns = time.clock_gettime_ns(time.CLOCK_MONOTONIC)
                presentation_barrier(name)
                index += 1
                capture_requested_ns = time.clock_gettime_ns(time.CLOCK_MONOTONIC)
                image, geometry = capture(f'{index:02}-{name}')
                difference = ImageStat.Stat(ImageChops.difference(previous, image).convert('L')).mean[0]
                report['steps'].append({'name': name, 'marker': marker, 'point': point,
                                        'content_geometry': geometry, 'mean_image_difference': difference,
                                        'marker_observed_ns': marker_observed_ns,
                                        'capture_requested_ns': capture_requested_ns})
                if difference < 1.0:
                    raise Failure(f'{name}: desktop image did not visibly change (mean difference {difference:.3f})')
                previous = image

            click('options', 116, 209, 'HP2_RETAIL_HUB screen=Options ')
            for name, y in [('Display', 129), ('Graphics', 169), ('Audio', 209), ('Gameplay', 249), ('Input', 289)]:
                click(name.lower(), 116, y, f'HP2_SETTINGS_SECTION selected={name}')
                if name == 'Input':
                    click('input-bindings', 418, 307, 'HP2_RETAIL_PAGE selected=FEInputPage ')
                    click('bindings-back', 116, 393, 'HP2_RETAIL_PAGE selected=FESoundVideoPage ')
                    click('input-bindings-again', 418, 307, 'HP2_RETAIL_PAGE selected=FEInputPage ')
                    click('bindings-back-again', 116, 393, 'HP2_RETAIL_PAGE selected=FESoundVideoPage ')
                click(name.lower() + '-back', 116, 393, 'HP2_RETAIL_PAGE selected=FEMainPage ')
            click('options-back', 116, 393, 'HP2_RETAIL_HUB screen=Main ')
            click('credits', 116, 249, 'HP2_RETAIL_PAGE selected=FECreditsPage ')
            click('credits-back', 116, 393, 'HP2_RETAIL_PAGE selected=FEMainPage ')
            click('new-game-slots', 116, 129, 'HP2_RETAIL_HUB screen=New ')
            click('new-game-back', 116, 393, 'HP2_RETAIL_HUB screen=Main ')
            click('load-game-slots', 116, 169, 'HP2_RETAIL_HUB screen=Load ')
            click('load-game-back', 116, 393, 'HP2_RETAIL_HUB screen=Main ')
            click('quit', 116, 289, 'HP2_RETAIL_HUB screen=Quit ')
            click('quit-cancel', 116, 169, 'HP2_RETAIL_HUB screen=Main ')
            # Only after testing Cancel, request normal shutdown to flush counters.
            _, before = inject(116, 289)
            wait_for(lambda: 'HP2_RETAIL_HUB screen=Quit ' in text()[before:], 'final quit prompt')
            inject(116, 129)
            process.wait(timeout=max(0.1, deadline - time.monotonic()))
            if process.returncode != 0:
                raise Failure(f'game exited with status {process.returncode}')
        counts = re.findall(r'WgpuDrv: frames presented=(\d+) occluded=(\d+) outdated=(\d+) other_failure=(\d+)', text())
        report['presentation_counts'] = counts
        if not counts or not any(int(row[0]) > 0 for row in counts):
            raise Failure('no positive real window presentation counter was reported')
        presents = [(int(start), int(end)) for start, end in re.findall(
            r'<HP2_NATIVE_PACING_GPU> kind=present start_ns=(\d+) end_ns=(\d+)', text())]
        for step in report['steps']:
            matching = [(start, end) for start, end in presents
                        if step['marker_observed_ns'] <= start <= end <= step['capture_requested_ns']]
            if not matching:
                raise Failure(f"{step['name']}: no real window presentation between transition and capture")
            step['presentations_before_capture'] = len(matching)
        report['status'] = 'pass'
    except Blocked as error:
        report.update(status='blocked', reason=str(error))
    except (Failure, OSError, ValueError, game_test.GameTestError, subprocess.SubprocessError) as error:
        report.update(status='fail', reason=str(error))
    finally:
        if process is not None:
            cleanup_errors = []
            action = 'none'
            if process.poll() is None:
                action = 'sigterm'
                error = game_test._signal_group(process.pid, smoke.hp2_proc.SIGTERM)
                if error:
                    cleanup_errors.append(error)
                try:
                    process.wait(timeout=game_test.TERMINATION_GRACE_SECONDS)
                except subprocess.TimeoutExpired:
                    action = 'sigkill'
                    error = game_test._signal_group(process.pid, smoke.hp2_proc.SIGKILL)
                    if error:
                        cleanup_errors.append(error)
                    try:
                        process.wait(timeout=game_test.KILL_GRACE_SECONDS)
                    except subprocess.TimeoutExpired:
                        action = 'failed'
                        cleanup_errors.append('child could not be reaped after SIGKILL')
            if process.returncode is not None and game_test._group_exists(process.pid):
                remaining_action, error = game_test._stop_remaining_group(process.pid)
                if remaining_action != 'none':
                    action = remaining_action
                if error:
                    cleanup_errors.append(error)
            smoke.hp2_proc.release_group(process.pid)
            report['process_group_cleanup'] = action
            report['exit_status'] = process.returncode
            if cleanup_errors:
                report['cleanup_error'] = '; '.join(cleanup_errors)
                if 'reason' not in report:
                    report['reason'] = 'child cleanup failed'
                report['status'] = 'fail'
        (artifacts / 'report.json').write_text(json.dumps(report, indent=2) + '\n')
        print(json.dumps(report, indent=2))
    return {'pass': 0, 'fail': 1, 'blocked': 3}[report['status']]


if __name__ == '__main__':
    raise SystemExit(main())
