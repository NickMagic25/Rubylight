/** Private games before anybody signs in at a Linux PC (Settings › This PC › Sleep and wake). */

/** What controllers still need: the package's rule, joining the group, a restart, or the devices. */
export type EarlyControllers = 'package' | 'group' | 'restart' | 'devices' | 'ready';

export interface BeforeSignIn {
  /**
   * Null where this user has no say: Windows, a Mac, a copy without the service, or a system whose
   * configuration decides (NixOS).
   */
  enabled: boolean | null;
  /** This user's services start with the PC. */
  linger?: boolean;
  controllers?: EarlyControllers;
  /** The command an administrator runs to let this user use controllers. */
  join?: string;
}

export interface Step {
  text: string;
  /** To run in a terminal on the PC. */
  command?: string;
}

/** What is still missing once the switch is on, in the order to do it. */
export function missing(state: BeforeSignIn): Step[] {
  if (!state.enabled) return [];
  const steps: Step[] = [];
  if (!state.linger) steps.push({ text: 'Your services don’t start with the PC yet. Run this on the PC:', command: 'loginctl enable-linger' });
  if (state.controllers === 'package') {
    steps.push({ text: 'Controllers before sign-in need Rubylight’s .deb, .rpm or Arch package.' });
  } else if (state.controllers === 'group') {
    steps.push({
      text: 'Controllers don’t work before sign-in yet. To allow them, run this on the PC and restart it. Every program of your user, also over SSH, can then type and click in the session of whoever sits at the PC. So do this only on a PC of your own, for a user you trust.',
      command: state.join,
    });
  } else if (state.controllers === 'restart') {
    steps.push({ text: 'Controllers work before sign-in once you restart this PC.' });
  } else if (state.controllers === 'devices') {
    steps.push({ text: 'Controllers don’t work before sign-in: Rubylight cannot open /dev/uinput or /dev/uhid. Restart this PC. If that doesn’t help, check for a udev rule of your own for them.' });
  }
  return steps;
}
