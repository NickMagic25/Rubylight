import assert from 'node:assert/strict';
import { test } from 'node:test';
import { createTestServer } from './test-server.mjs';

globalThis.location = new URL('http://localhost/');
globalThis.window = new EventTarget();
const server = await createTestServer();
const { readSize, sizeErrors, storedSizes, MAX_SIZES } = await server.ssrLoadModule('/src/lib/display-sizes.ts');
const { schema } = await server.ssrLoadModule('/src/lib/settings-schema.ts');
const { linuxSettings } = await server.ssrLoadModule('/src/lib/schema/linux.ts');
const values = await server.ssrLoadModule('/src/components/settings/values.ts');
const { default: SettingControl } = await server.ssrLoadModule('/src/components/settings/SettingControl.svelte');
const { render } = await server.ssrLoadModule('svelte/server');

const setting = schema.settings.find((entry) => entry.key === 'virtual_display_sizes');
const errors = (...sizes) => sizeErrors(sizes.map(readSize));

test('only a Windows host offers own sizes', () => {
  assert.equal(setting.control.kind, 'display-sizes');
  assert.ok(!linuxSettings([setting]).some((entry) => entry.key === setting.key));
});

test('a size is checked while it is typed', () => {
  assert.deepEqual(errors('1280x1024', '640x480@75', '720x576@59.94', '2560x1080', '1080x1920'), ['', '', '', '', '']);
  // A new row says nothing yet, a half-filled one says what is missing.
  assert.deepEqual(errors('x', '1280x', 'x1024'), ['', 'Enter a width and a height.', 'Enter a width and a height.']);
  for (const odd of ['1281x1024', '1280x1023']) assert.match(errors(odd)[0], /even/);
  for (const size of ['100x480', '8000x4000', '640x100', '640x5000', '12.5x480', 'axb']) assert.match(errors(size)[0], /320 to 7680/, size);
  for (const rate of ['1280x1024@5', '1280x1024@2000', '1280x1024@fast']) assert.match(errors(rate)[0], /24 to 1000/, rate);
  assert.match(errors('1024x768')[0], /already has/);
  assert.deepEqual(errors('1280x1024', '1280x1024@75').map(Boolean), [false, true]);
});

test('a save drops empty rows and keeps the short spelling', () => {
  assert.deepEqual(storedSizes(['1280 x 1024@60', 'x', '0640×0480@75']), ['1280x1024@60', '640x480@75']);
  assert.deepEqual(values.patchValue(setting, ['1280x1024@', 'x']), ['1280x1024']);
  assert.deepEqual(values.describeDefault(setting), { text: 'None', literal: false });
});

test('the editor shows each size with its fields, its mistake and no ninth row', () => {
  const html = (value) => render(SettingControl, { props: { setting, id: 'sizes', value, onchange() {} } }).body;
  const one = html(['1281x1024@75']);
  for (const shown of ['1281', '1024', '75']) assert.match(one, new RegExp(`value="${shown}"`));
  assert.match(one, /id="sizes-0-error"[^>]*>Width and height must be even numbers/);
  assert.match(one, /Add size/);
  const full = Array.from({ length: MAX_SIZES }, (_, at) => `${640 + at * 2}x480`);
  assert.doesNotMatch(html(full), /Add size/);
});

test('an older display driver is named only once there are sizes it does not know', () => {
  const caution = (sizes, known) => setting.cautionWhen(
    values.withHostGates({ virtual_display_sizes: sizes }, { features: { virtual_display_sizes: known } }),
  );
  assert.match(caution(['1280x1024'], false), /driver on this PC is updated/);
  assert.equal(caution([], false), undefined);
  assert.equal(caution(['1280x1024'], true), undefined);
  // No driver answered: what is missing then is said elsewhere.
  assert.equal(caution(['1280x1024'], null), undefined);
});
