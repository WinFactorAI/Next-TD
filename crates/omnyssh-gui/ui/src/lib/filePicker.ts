// Native file/folder pickers (tauri-plugin-dialog) for the terminal's upload and
// download. Thin wrappers so callers and tests deal with plain paths, and so the
// plugin import lives in exactly one place.

/** Pick local files to upload (several at once — a batch). Null when cancelled. */
export async function pickUploadFiles(): Promise<string[] | null> {
  const { open } = await import('@tauri-apps/plugin-dialog');
  const picked = await open({ multiple: true, directory: false });
  return picked === null ? null : Array.isArray(picked) ? picked : [picked];
}

/** Pick one local folder — to upload whole, or for downloads to land in. Null when
 *  cancelled. */
export async function pickFolder(): Promise<string | null> {
  const { open } = await import('@tauri-apps/plugin-dialog');
  const picked = await open({ multiple: false, directory: true });
  return typeof picked === 'string' ? picked : null;
}
