// USB devices the paired devices use on this PC, as the console lists them.
import type { UsbAttachment, UsbHostState } from '../../lib/api';

/** The devices by the paired device they come from, then by name. */
export function inOrder(devices: UsbAttachment[]): UsbAttachment[] {
  return [...devices].sort((a, b) => a.client.localeCompare(b.client) || a.name.localeCompare(b.name) || a.id - b.id);
}

const hex = (n: number) => n.toString(16).padStart(4, '0');

/** `046d:c52b`, as `lsusb` and Device Manager spell it. */
export function usbId(device: Pick<UsbAttachment, 'vid' | 'pid'>): string {
  return `${hex(device.vid)}:${hex(device.pid)}`;
}

/** The line under a device's name: where it comes from, or what is wrong. */
export function usbState(device: Pick<UsbAttachment, 'state' | 'client'>): { label: string; warn: boolean } {
  switch (device.state) {
    case 'waiting':
    case 'opening':
      return { label: `On its way from ${device.client}`, warn: false };
    case 'locked':
      return { label: `From ${device.client}, waits until somebody signs in here`, warn: false };
    case 'detaching':
      return { label: `On its way back to ${device.client}`, warn: false };
    case 'detach_failed':
      return { label: `${device.client} could not get it back`, warn: true };
    default:
      // Also a state only a newer host knows.
      return { label: `From ${device.client}`, warn: false };
  }
}

/** The line under "This PC". */
export function hostState(state: UsbHostState): { label: string; warn: boolean } {
  switch (state) {
    case 'needs_setup':
      return { label: 'Needs one step', warn: true };
    case 'setting_up':
      return { label: 'Getting ready. USB devices on this PC may stop for a moment.', warn: false };
    case 'needs_restart':
      return { label: 'Restart this PC once', warn: true };
    case 'needs_administrator':
      return { label: 'Its administrator has to install the USB/IP driver', warn: true };
    case 'off':
      return { label: 'Off for every device', warn: false };
    default:
      return { label: 'On for your own devices', warn: false };
  }
}
