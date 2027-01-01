// The virtual_display_sizes setting: sizes a game can choose on the virtual display besides the
// ones it lists by itself. The host reads a JSON list of "1280x1024" or "1280x1024@75"
// (config/display_sizes.rs), so the console checks every rule the host does while typing.

export interface DisplaySize {
  width: string;
  height: string;
  /** Hertz; empty means the display's own. */
  refresh: string;
}

/** config/display_sizes.rs, MAX_DISPLAY_SIZES. */
export const MAX_SIZES = 8;

/** What every stream's display lists by itself where the picture is large enough. */
const LISTED: ReadonlySet<string> = new Set([
  '800x600', '1024x768', '1280x960', '1600x1200', '1280x720', '1920x1080', '2560x1440',
]);

/** A stored entry, or a row still being typed: whatever is missing stays empty. */
export function readSize(text: string): DisplaySize {
  const [size = '', refresh = ''] = text.split('@');
  const [width = '', height = ''] = size.split(/[x×]/i);
  return { width: width.trim(), height: height.trim(), refresh: refresh.trim() };
}

export function sizeText({ width, height, refresh }: DisplaySize): string {
  return `${width.trim()}x${height.trim()}${refresh.trim() ? `@${refresh.trim()}` : ''}`;
}

const blank = (size: DisplaySize) => !size.width && !size.height && !size.refresh;
const whole = (text: string) => (/^\d{1,5}$/.test(text) ? Number(text) : NaN);
const between = (value: number, min: number, max: number) => value >= min && value <= max;

function problem(size: DisplaySize, index: number, all: readonly DisplaySize[]): string {
  if (blank(size)) return '';
  const width = whole(size.width);
  const height = whole(size.height);
  if (!size.width || !size.height) return 'Enter a width and a height.';
  if (!between(width, 320, 7680) || !between(height, 200, 4320)) {
    return 'The width can be 320 to 7680 and the height 200 to 4320.';
  }
  if (width % 2 || height % 2) return 'Width and height must be even numbers.';
  if (size.refresh && !(/^\d{1,4}(\.\d{1,3})?$/.test(size.refresh) && between(Number(size.refresh), 24, 1000))) {
    return 'The refresh rate can be 24 to 1000 Hz.';
  }
  const same = `${width}x${height}`;
  if (LISTED.has(same)) return 'The virtual display already has this size.';
  if (all.some((other, at) => at < index && `${whole(other.width)}x${whole(other.height)}` === same)) {
    return 'This size is already in your list.';
  }
  return '';
}

/** What is wrong with each row, or an empty string. A row left blank is dropped on save. */
export function sizeErrors(sizes: readonly DisplaySize[]): string[] {
  return sizes.map((size, index) => problem(size, index, sizes));
}

/** The entries as the host stores them. */
export function storedSizes(entries: readonly string[]): string[] {
  return entries
    .map(readSize)
    .filter((size) => !blank(size))
    .map(({ width, height, refresh }) => sizeText({
      width: String(whole(width)),
      height: String(whole(height)),
      refresh,
    }));
}
