import assert from 'node:assert/strict';
import { test } from 'node:test';
import { createTestServer } from './test-server.mjs';

globalThis.location = new URL('http://localhost/');
globalThis.window = new EventTarget();
const server = await createTestServer();
const { missing } = await server.ssrLoadModule('/src/lib/before-sign-in.ts');

const join = 'sudo usermod -aG rubylight-input player';
const on = { enabled: true, linger: true, controllers: 'ready', join };

test('nothing is asked for while the switch is off or not there', () => {
  assert.deepEqual(missing({ enabled: null }), []);
  // Another user of a NixOS PC: a command would change nothing for them.
  assert.deepEqual(missing({ enabled: null, linger: false, controllers: 'group', join }), []);
  assert.deepEqual(missing({ enabled: false, linger: false, controllers: 'group', join }), []);
});

test('the switch names what is missing, with the command for it', () => {
  assert.deepEqual(missing(on), []);
  assert.deepEqual(missing({ ...on, linger: false }).map((step) => step.command), ['loginctl enable-linger']);
  assert.deepEqual(missing({ ...on, linger: false, controllers: 'group' }).map((step) => step.command), ['loginctl enable-linger', join]);
  for (const [controllers, words] of [['package', /package/], ['group', /SSH.*type and click in the session of whoever sits at the PC.*only on a PC of your own.*trust/], ['restart', /restart this PC/], ['devices', /uinput/]]) {
    const [step, more] = missing({ ...on, controllers });
    assert.match(step.text, words);
    assert.equal(more, undefined);
  }
});
