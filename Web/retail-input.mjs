const GAMEPAD_BUTTONS = [201, 202, 200, 203, 204, 205, 210, 211, 206, 27, 208, 209, 240, 241, 242, 243];
const GAMEPAD_AXES = [224, 225, 232, 233, 226, 227];
const KEY_CODES = new Map(Object.entries({
  Escape: 27, Enter: 13, Space: 32, ArrowLeft: 37, ArrowUp: 38, ArrowRight: 39, ArrowDown: 40,
  ShiftLeft: 16, ShiftRight: 16, ControlLeft: 17, ControlRight: 17, Tab: 9,
}));
const PRESS = 1;
const RELEASE = 3;
const AXIS = 4;

// Each source owns only the presses it issued. Multiple devices can hold
// the same engine binding without one device's removal releasing the other.
export function heldInput(emit) {
  const keys = new Map();
  return {
    down(source, key) {
      let owners = keys.get(key);
      if (!owners) {
        owners = new Set();
        keys.set(key, owners);
        emit(key, PRESS, 0);
      }
      owners.add(source);
    },
    up(source, key) {
      const owners = keys.get(key);
      if (owners?.delete(source) && owners.size === 0) {
        keys.delete(key);
        emit(key, RELEASE, 0);
      }
    },
    releaseWhere(owns) {
      for (const [key, owners] of keys) {
        for (const owner of owners) {
          if (owns(owner)) this.up(owner, key);
        }
      }
    },
  };
}

const limit = (value, min, max) => Math.min(max, Math.max(min, value));

export function createGamepadInput(input, emit, movePointer, read = () => navigator.getGamepads?.()) {
  let active = null;
  const pressed = new Map();
  const axes = GAMEPAD_AXES.map(() => 0);
  let armed = true;

  function neutralize() {
    input.releaseWhere(source => source.startsWith('pad:'));
    pressed.clear();
    for (let index = 0; index < axes.length; index++) {
      if (axes[index]) emit(GAMEPAD_AXES[index], AXIS, 0);
      axes[index] = 0;
    }
  }

  return {
    disconnect(pad) {
      if (active?.index === pad.index && active.id === pad.id) {
        neutralize();
        active = null;
      }
    },
    suspend() {
      neutralize();
      active = null;
      armed = false;
    },
    step(menu, dt) {
      const pads = Array.from(read() ?? []).filter(pad => pad?.connected && pad.mapping === 'standard');
      let pad = active && pads.find(candidate => candidate.index === active.index && candidate.id === active.id);
      if (!pad) {
        if (active) neutralize();
        pad = pads[0];
        active = pad ? { index: pad.index, id: pad.id } : null;
      }
      if (!pad) { armed = true; return; }
      const stick = pad.axes.slice(0, 4).map(value => Math.abs(value) < 0.2 ? 0 : limit(value, -1, 1));
      if (!armed) {
        armed = !stick.some(Boolean) && !pad.buttons.some(button => button.pressed || button.value >= 0.5);
        return;
      }
      if (menu) {
        const dpadX = Number(!!pad.buttons[15]?.pressed) - Number(!!pad.buttons[14]?.pressed);
        const dpadY = Number(!!pad.buttons[13]?.pressed) - Number(!!pad.buttons[12]?.pressed);
        movePointer(limit((stick[0] ?? 0) + dpadX, -1, 1) * dt,
          limit((stick[1] ?? 0) + dpadY, -1, 1) * dt);
      }
      const values = [...stick, ...Array(4 - stick.length).fill(0), pad.buttons[6]?.value ?? 0, pad.buttons[7]?.value ?? 0];
      for (let index = 0; index < values.length; index++) {
        const value = menu ? 0 : values[index];
        if (axes[index] !== value) emit(GAMEPAD_AXES[index], AXIS, value);
        axes[index] = value;
      }
      for (const [index, engineKey] of GAMEPAD_BUTTONS.entries()) {
        const button = pad.buttons[index];
        const trigger = index === 6 || index === 7;
        const down = trigger ? (button?.value ?? 0) >= (pressed.has(index) ? 0.25 : 0.5) : button?.pressed;
        const source = `pad:${index}`;
        if (!down) {
          if (pressed.has(index)) input.up(source, pressed.get(index));
          pressed.delete(index);
        } else if (!pressed.has(index)) {
          // Release the same binding even if the press opened or closed a menu.
          const key = menu && index === 0 ? 1 : menu && index === 1 ? 27 : engineKey;
          pressed.set(index, key);
          input.down(source, key);
        }
      }
    },
  };
}

/// Installs input for the Rust Emscripten retail canvas.
export function attachRetailInput(canvas, engine) {
  const events = [];
  const key = (code, action, delta) => events.push(() => engine._hp2_web_key(code, action, delta));
  const input = heldInput(key);
  let x = canvas.width / 2, y = canvas.height / 2;
  const position = () => {
    const currentX = x, currentY = y;
    events.push(() => engine._hp2_web_pointer(currentX, currentY));
  };
  const gamepad = createGamepadInput(input, key, (dx, dy) => {
    if (!dx && !dy) return;
    x = limit(x + dx * canvas.width * 0.8, 0, canvas.width - 1);
    y = limit(y + dy * canvas.height * 0.8, 0, canvas.height - 1);
    position();
  });
  window.addEventListener('gamepaddisconnected', event => gamepad.disconnect(event.gamepad));
  const pointer = event => {
    if (document.pointerLockElement === canvas) {
      if (event.movementX) key(228, AXIS, event.movementX);
      if (event.movementY) key(229, AXIS, -event.movementY);
      return;
    }
    const bounds = canvas.getBoundingClientRect();
    x = (event.clientX - bounds.left) * canvas.width / bounds.width;
    y = (event.clientY - bounds.top) * canvas.height / bounds.height;
    position();
  };
  canvas.tabIndex = 0;
  canvas.addEventListener('pointermove', pointer);
  for (const type of ['pointerdown', 'pointerup']) canvas.addEventListener(type, event => {
    const code = [1, 4, 2][event.button];
    if (!code) return;
    const source = `pointer:${event.pointerId}:${event.button}`;
    if (type === 'pointerdown') {
      canvas.focus();
      if (!engine._hp2_web_menu_pointer() && document.pointerLockElement !== canvas) {
        Promise.resolve(canvas.requestPointerLock()).catch(console.warn);
      } else if (document.pointerLockElement !== canvas) {
        canvas.setPointerCapture(event.pointerId);
      }
      pointer(event);
      input.down(source, code);
    } else {
      pointer(event);
      input.up(source, code);
    }
    event.preventDefault();
  });
  for (const type of ['pointercancel', 'lostpointercapture']) canvas.addEventListener(type, event => {
    input.releaseWhere(source => source.startsWith(`pointer:${event.pointerId}:`));
  });
  canvas.addEventListener('contextmenu', event => event.preventDefault());
  canvas.addEventListener('blur', () => input.releaseWhere(source => !source.startsWith('pad:')));
  window.addEventListener('blur', () => {
    input.releaseWhere(() => true);
    gamepad.suspend();
  });
  for (const type of ['keydown', 'keyup']) canvas.addEventListener(type, event => {
    const code = KEY_CODES.get(event.code) ?? (/^Key[A-Z]$/.test(event.code) ? event.code.charCodeAt(3) : 0);
    if (!code) return;
    const source = `keyboard:${event.code}`;
    if (type === 'keydown') input.down(source, code); else input.up(source, code);
    event.preventDefault();
  });
  return dt => {
    if (document.hasFocus()) gamepad.step(!!engine._hp2_web_menu_pointer(), limit(dt, 0, 0.1));
    for (const event of events.splice(0)) if (!event()) throw Error('Engine input failed');
  };
}
