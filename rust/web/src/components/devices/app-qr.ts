/** The page with the app for every device. A phone that opens it gets its own button first. */
export const APP_PAGE = 'rubylight.de/nightjar';

/** The code for `https://` + APP_PAGE (`qrencode -l M`), one number a row: it never changes, so nobody asks the PC for it. */
export const APP_ROWS = [
  0x1fdb3f7f, 0x10536941, 0x1746e55d, 0x17541a5d, 0x17488a5d, 0x10444f41, 0x1fd5557f, 0x001bce00, 0x16eadc4b, 0x090c3ef1,
  0x17e868c6, 0x1683e351, 0x0fe3182c, 0x1a808e47, 0x11574617, 0x0400a512, 0x137805ba, 0x0d0f892e, 0x16630c34, 0x03ac3ac4,
  0x0de1adfc, 0x0019e51f, 0x1fd09b5a, 0x105c171b, 0x174969f5, 0x175bdd9a, 0x1755f825, 0x104257ca, 0x1fd06b2a,
];
