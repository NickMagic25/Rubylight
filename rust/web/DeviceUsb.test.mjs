import assert from 'node:assert/strict';
import { test } from 'node:test';
import { createTestServer } from './test-server.mjs';

globalThis.location = new URL('http://localhost/');
globalThis.window = new EventTarget();
const server = await createTestServer();
const { toDraft, changes, savingEndsStream, usesUsb } = await server.ssrLoadModule('/src/components/devices/device.ts');
const { hostState, inOrder, usbId, usbState } = await server.ssrLoadModule('/src/components/devices/usb.ts');
const { render } = await server.ssrLoadModule('svelte/server');
const UsbDevices = (await server.ssrLoadModule('/src/components/devices/UsbDevices.svelte')).default;
const DevicePermissions = (await server.ssrLoadModule('/src/components/devices/DevicePermissions.svelte')).default;
const client = extra => ({ uuid: 'u', name: 'Phone', perm: 0x071f1f00, enabled: true, connected: false, own_device: true, ...extra });
const device = extra => ({
  id: 1, client: 'Phone', name: 'Flash drive', vid: 0x0781, pid: 0x5581, class: 8, speed: 3, busid: '1-2',
  state: 'attached', port: 2, since_unix_ms: 0, error: null, ...extra,
});

const MOUSE = 1 << 11;
const uses = extra => usesUsb(toDraft(client(extra)));

test("an own device follows Keyboard and Mouse until its owner answers, as the host decides", () => {
  assert.equal(uses({}), true);
  assert.equal(uses({ perm: 0x071f1f00 & ~MOUSE }), false);
  assert.equal(uses({ allow_usb: true, perm: 0x03000000 }), true);
  assert.equal(uses({ allow_usb: false }), false);
  // A stored answer that is no JSON true is a no.
  for (const value of [1, '1', 'true', [true]]) assert.equal(uses({ allow_usb: value }), false, String(value));
  // A browser, or somebody who came by an invite: only a yes counts, and only with both.
  assert.equal(uses({ own_device: false }), false);
  assert.equal(uses({ own_device: false, allow_usb: true }), true);
  assert.equal(uses({ own_device: false, allow_usb: true, perm: 0x071f1f00 & ~MOUSE }), false);
});

test("the owner's yes and no are both saved, and losing USB ends a stream", () => {
  const unasked = toDraft(client({}));
  const no = { ...unasked, allow_usb: false };
  assert.deepEqual(changes(unasked, no), { allow_usb: false });
  assert.deepEqual(changes(no, { ...no, allow_usb: true }), { allow_usb: true });
  assert.deepEqual(changes(unasked, { ...unasked, name: 'Tablet' }), { name: 'Tablet' });
  // The host disconnects a device that loses USB (web/clients.rs), not one that gets it or keeps it.
  assert.equal(savingEndsStream(true, unasked, no), true);
  assert.equal(savingEndsStream(true, unasked, { ...unasked, allow_usb: true }), false);
  assert.equal(savingEndsStream(true, no, unasked), false);
  assert.equal(savingEndsStream(false, unasked, no), false);
});

test('the tick shows what applies, and says what it follows', () => {
  const page = extra => render(DevicePermissions, { props: { draft: toDraft(client(extra)) } }).body
    .match(/<label[^>]*>(?:(?!<\/label>)[\s\S])*USB devices: [\s\S]*/)[0];
  assert.match(page({}), /^<label[^>]*>\s*(?:<!--.*?-->)*\s*<input[^>]*checked[\s\S]*follow Keyboard and Mouse/);
  assert.doesNotMatch(page({ allow_usb: false }).split('</label>')[0], /checked/);
  assert.doesNotMatch(page({ allow_usb: false }), /follow Keyboard and Mouse/);
  assert.match(page({ own_device: false }), /need Keyboard and Mouse too/);
});

test('devices stand in the order of the device they come from, then of their names', () => {
  const list = [
    device({ id: 3, client: 'Tablet', name: 'Gamepad' }),
    device({ id: 2, name: 'Keyboard' }),
    device({ id: 1, name: 'Flash drive' }),
  ];
  assert.deepEqual(inOrder(list).map(d => d.id), [1, 2, 3]);
  assert.deepEqual(inOrder([]), []);
});

test('a row says where the device comes from, and what is wrong in the same line', () => {
  assert.equal(usbId({ vid: 0x46d, pid: 0xc52b }), '046d:c52b');
  assert.deepEqual(usbState(device({})), { label: 'From Phone', warn: false });
  assert.equal(usbState(device({ state: 'waiting' })).label, 'On its way from Phone');
  assert.deepEqual(usbState(device({ state: 'locked' })), { label: 'From Phone, waits until somebody signs in here', warn: false });
  assert.equal(usbState(device({ state: 'opening' })).label, 'On its way from Phone');
  assert.equal(usbState(device({ state: 'detaching' })).label, 'On its way back to Phone');
  assert.deepEqual(usbState(device({ state: 'detach_failed' })), { label: 'Phone could not get it back', warn: true });
  // A state only a newer host knows still says where the device comes from.
  assert.equal(usbState(device({ state: 'resetting' })).label, 'From Phone');
});

const panel = props => render(UsbDevices, { props: { devices: [], ondetach() {}, onretry() {}, onswitch() {}, ...props } }).body;

test('the panel lists every device with its one button, and a failure with its reason', () => {
  const html = panel({
    host: 'ready',
    devices: [device({}), device({ id: 2, client: 'Tablet', name: 'Gamepad', state: 'detach_failed', error: 'usbip detach failed' })],
  });
  assert.doesNotMatch(html, /Experimental/);
  assert.match(html, /This PC[\s\S]*Flash drive[\s\S]*From Phone[\s\S]*Give back[\s\S]*0781:5581 · 1-2[\s\S]*Gamepad[\s\S]*Tablet could not get it back[\s\S]*Give back[\s\S]*usbip detach failed/);
  assert.match(panel({ error: 'timed out' }), /role="alert"[\s\S]*Could not load USB devices\.[\s\S]*<details(?![^>]*open)[\s\S]*timed out[\s\S]*Retry/);
});

test('one line says what USB devices are for until this PC takes them', () => {
  const line = /Use a wheel, stick or headset plugged into your device on this PC\./;
  for (const host of ['needs_setup', 'setting_up', 'needs_administrator']) assert.match(panel({ host }), line, host);
  for (const host of ['ready', 'needs_restart', 'off', null]) assert.doesNotMatch(panel({ host }), line, String(host));
});

test('after a first installation the page names the restart as what to try, only while it is ready', () => {
  const line = /If a USB device does not appear, restart this PC once\./;
  assert.match(panel({ host: 'ready', restartMayHelp: true }), line);
  assert.doesNotMatch(panel({ host: 'ready' }), line);
  for (const host of ['needs_setup', 'needs_restart', 'off']) assert.doesNotMatch(panel({ host, restartMayHelp: true }), line, host);
});

test('this PC needs one press before it takes a device, and is a switch afterwards', () => {
  const toggle = /type="checkbox"/;
  assert.match(panel({ host: 'needs_setup' }), /This PC[\s\S]*Needs one step[\s\S]*Set up/);
  assert.doesNotMatch(panel({ host: 'needs_setup' }), toggle);
  // Why it failed stands there in full, and the same button tries again.
  const failed = panel({ host: 'needs_setup', hostError: 'Windows refused the driver.' });
  assert.match(failed, /role="alert"[\s\S]*could not be set up[\s\S]*<p[^>]*>Windows refused the driver\.<\/p>[\s\S]*Try again/);
  assert.doesNotMatch(failed, /Details|Set up</);
  assert.doesNotMatch(panel({ host: 'ready', hostError: 'Windows refused the driver.' }), /role="alert"|Try again/);
  assert.match(panel({ host: 'setting_up' }), /Getting ready/);
  assert.match(panel({ host: 'ready' }), /On for your own devices[\s\S]*type="checkbox"[^>]*checked/);
  assert.match(panel({ host: 'needs_restart' }), /Restart this PC once[\s\S]*type="checkbox"/);
  assert.match(panel({ host: 'off' }), /Off for every device/);
  assert.doesNotMatch(panel({ host: 'off' }), /type="checkbox"[^>]*checked/);
  // On Linux the system's own driver is its administrator's to install.
  assert.match(panel({ host: 'needs_administrator' }), /administrator[\s\S]*Show how/);
  assert.doesNotMatch(panel({ host: 'needs_administrator' }), toggle);
  assert.equal(hostState('ready').warn, false);
});
