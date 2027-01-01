// Thin typed wrappers over the generated command bindings (tech-gui.md §3.5).
// Components call these, never `invoke` directly.

import type { Channel } from '@tauri-apps/api/core';
import { commands } from '$lib/bindings';
import type {
  ApiAssetBatchDto,
  ApiCommandBatchDto,
  ApiPingDto,
  BlockDecisionDto,
  DiffEndpointDto,
  DiffMergeDto,
  DiffResultDto,
  DiffTextDto,
  FileEntryDto,
  HostDto,
  HostInputDto,
  ImportSummaryDto,
  SnippetDto,
  SqlColumnDto,
  SqlConnectDto,
  SqlConnectionDto,
  SqlConnectionInputDto,
  SqlResultDto,
  SqlScriptDto,
  SqlSyncCountsDto,
  SqlTableDto,
  TerminalBytes,
  TraySupportDto,
  UpdateConfigDto,
  SearchHitDto,
  UpdateInfoDto
} from '$lib/bindings';

export async function listHosts(): Promise<HostDto[]> {
  const res = await commands.listHosts();
  if (res.status === 'error') throw new Error(res.error.message);
  return res.data;
}

/** Reload hosts from disk and (re)start the pollers; broadcasts `hosts-loaded`. */
export async function reloadHosts(): Promise<void> {
  const res = await commands.reloadHosts();
  if (res.status === 'error') throw new Error(res.error.message);
}

/** Add or edit a manual host in `hosts.toml`. Call `reloadHosts` after to refresh. */
export async function saveHost(input: HostInputDto): Promise<void> {
  const res = await commands.saveHost(input);
  if (res.status === 'error') throw new Error(res.error.message);
}

/** Delete a manual host by name. A missing / SSH-config name is a no-op success. */
export async function deleteHost(name: string): Promise<void> {
  const res = await commands.deleteHost(name);
  if (res.status === 'error') throw new Error(res.error.message);
}

/** Read the saved snippets from the shared `snippets.toml`. */
export async function listSnippets(): Promise<SnippetDto[]> {
  const res = await commands.listSnippets();
  if (res.status === 'error') throw new Error(res.error.message);
  return res.data;
}

/** Upsert one snippet by name and persist the whole list. */
export async function saveSnippet(snippet: SnippetDto): Promise<void> {
  const res = await commands.saveSnippet(snippet);
  if (res.status === 'error') throw new Error(res.error.message);
}

/** Delete the snippet named `name` and persist. */
export async function deleteSnippet(name: string): Promise<void> {
  const res = await commands.deleteSnippet(name);
  if (res.status === 'error') throw new Error(res.error.message);
}

/** Run a snippet on one or more hosts; results arrive as `snippet-result` events. */
export async function executeSnippet(
  snippetName: string,
  hostNames: string[],
  params: Record<string, string>
): Promise<void> {
  const res = await commands.executeSnippet(snippetName, hostNames, params);
  if (res.status === 'error') throw new Error(res.error.message);
}

/** Open a terminal for `hostName`, streaming raw output into `onOutput`; returns the
 *  public session id used by the write/resize/close wrappers (tech-gui.md §3.3/§4.2). */
export async function terminalOpen(
  hostName: string,
  cols: number,
  rows: number,
  onOutput: Channel<TerminalBytes>
): Promise<number> {
  const res = await commands.terminalOpen(hostName, cols, rows, onOutput);
  if (res.status === 'error') throw new Error(res.error.message);
  return res.data;
}

/** Send keystrokes (UTF-8 bytes) to a terminal. */
export async function terminalWrite(sessionId: number, data: number[]): Promise<void> {
  const res = await commands.terminalWrite(sessionId, data);
  if (res.status === 'error') throw new Error(res.error.message);
}

/** Reflow a terminal to `cols` x `rows`. */
export async function terminalResize(sessionId: number, cols: number, rows: number): Promise<void> {
  const res = await commands.terminalResize(sessionId, cols, rows);
  if (res.status === 'error') throw new Error(res.error.message);
}

/** Close a terminal and its connection. Idempotent for an already-closed id. */
export async function terminalClose(sessionId: number): Promise<void> {
  const res = await commands.terminalClose(sessionId);
  if (res.status === 'error') throw new Error(res.error.message);
}

/** Open an SFTP session for `hostName`; returns the public session id the sftp_*
 *  wrappers use, and the tab's `sftp-*` events carry (tech-gui.md §3.4/§4.2). */
export async function sftpOpen(hostName: string): Promise<number> {
  const res = await commands.sftpOpen(hostName);
  if (res.status === 'error') throw new Error(res.error.message);
  return res.data;
}

/** List a remote directory; the result arrives as `sftp-dir-listed`. */
export async function sftpList(sessionId: number, path: string): Promise<void> {
  const res = await commands.sftpList(sessionId, path);
  if (res.status === 'error') throw new Error(res.error.message);
}

/** Upload a local file or folder to a remote path; progress arrives as `transfer-progress`. */
export async function sftpUpload(sessionId: number, local: string, remote: string): Promise<void> {
  const res = await commands.sftpUpload(sessionId, local, remote);
  if (res.status === 'error') throw new Error(res.error.message);
}

/** Download a remote file or folder to a local path; progress arrives as
 *  `transfer-progress`. */
export async function sftpDownload(
  sessionId: number,
  local: string,
  remote: string
): Promise<void> {
  const res = await commands.sftpDownload(sessionId, local, remote);
  if (res.status === 'error') throw new Error(res.error.message);
}

/** Copy a remote file or folder on this session's host into a directory on
 *  another host, streamed through this app; progress arrives as
 *  `transfer-progress` and completion as `sftp-op-done`, both on this session. */
export async function sftpRelay(
  sessionId: number,
  remote: string,
  dstHostName: string,
  dstDir: string
): Promise<void> {
  const res = await commands.sftpRelay(sessionId, remote, dstHostName, dstDir);
  if (res.status === 'error') throw new Error(res.error.message);
}

/** Create a remote directory; completion arrives as `sftp-op-done`. */
export async function sftpMkdir(sessionId: number, path: string): Promise<void> {
  const res = await commands.sftpMkdir(sessionId, path);
  if (res.status === 'error') throw new Error(res.error.message);
}

/** Rename / move a remote path; completion arrives as `sftp-op-done`. */
export async function sftpRename(sessionId: number, from: string, to: string): Promise<void> {
  const res = await commands.sftpRename(sessionId, from, to);
  if (res.status === 'error') throw new Error(res.error.message);
}

/** Delete a remote file (or empty directory); completion arrives as `sftp-op-done`. */
export async function sftpDelete(sessionId: number, path: string): Promise<void> {
  const res = await commands.sftpDelete(sessionId, path);
  if (res.status === 'error') throw new Error(res.error.message);
}

/** Request a remote file preview; the bytes arrive as `file-preview`. */
export async function sftpPreview(sessionId: number, path: string): Promise<void> {
  const res = await commands.sftpPreview(sessionId, path);
  if (res.status === 'error') throw new Error(res.error.message);
}

/** Read one page of a remote file for the viewer; it arrives as `file-range`,
 *  or `file-range-failed` when the read itself fails. Keep one outstanding. */
export async function sftpReadRange(
  sessionId: number,
  path: string,
  offset: number,
  len: number
): Promise<void> {
  const res = await commands.sftpReadRange(sessionId, path, offset, len);
  if (res.status === 'error') throw new Error(res.error.message);
}

/** Write an edited file's whole new content back; progress arrives as
 *  `transfer-progress` and completion as `sftp-op-done`, on this session. */
export async function sftpWrite(
  sessionId: number,
  remote: string,
  content: string
): Promise<void> {
  const res = await commands.sftpWrite(sessionId, remote, content);
  if (res.status === 'error') throw new Error(res.error.message);
}

/** Cancel the session's running transfer; its `sftp-op-done` says it was cancelled. */
export async function sftpCancel(sessionId: number): Promise<void> {
  const res = await commands.sftpCancel(sessionId);
  if (res.status === 'error') throw new Error(res.error.message);
}

/** Close an SFTP session and its connection. Idempotent for an already-closed id. */
export async function sftpClose(sessionId: number): Promise<void> {
  const res = await commands.sftpClose(sessionId);
  if (res.status === 'error') throw new Error(res.error.message);
}

/** List a local directory (returns directly — no event). */
export async function listLocalDir(path: string): Promise<FileEntryDto[]> {
  const res = await commands.listLocalDir(path);
  if (res.status === 'error') throw new Error(res.error.message);
  return res.data;
}

/** The roots the local pane can switch to: drive letters on Windows, `/` elsewhere. */
export async function listLocalRoots(): Promise<string[]> {
  return commands.listLocalRoots();
}

/** Read up to 4 KiB of a local file as UTF-8 for preview. */
export async function previewLocalFile(path: string): Promise<string> {
  const res = await commands.previewLocalFile(path);
  if (res.status === 'error') throw new Error(res.error.message);
  return res.data;
}

/** Compare two files — `left` the base, `right` the target — and return the
 *  whole outcome in one piece: what kind of difference, each side's facts,
 *  and for a text compare the line arrays and blocks the side-by-side view
 *  renders. A read, not a queue op: nothing travels as an event. */
export async function diffOpen(
  left: DiffEndpointDto,
  right: DiffEndpointDto
): Promise<DiffResultDto> {
  const res = await commands.diffOpen(left, right);
  if (res.status === 'error') throw new Error(res.error.message);
  return res.data;
}

/** Build a text compare's merge from the per-block decisions: every `toRight`
 *  block splices its left lines over its right ones, every `toLeft` block the
 *  reverse — each side with an applied block comes back whole, the other as
 *  null. The caller writes each present side to wherever that side lives. */
export async function diffApply(
  diff: DiffTextDto,
  decisions: BlockDecisionDto[]
): Promise<DiffMergeDto> {
  // A pure computation that cannot fail: the command returns the merge
  // directly, not the ok/error envelope.
  return commands.diffApply(diff, decisions);
}

/** Write a compare merge's content to a local file, whole. */
export async function writeLocalFile(path: string, content: string): Promise<void> {
  const res = await commands.writeLocalFile(path, content);
  if (res.status === 'error') throw new Error(res.error.message);
}

/** Start auto SSH-key setup for a host; progress + the outcome arrive as `key-setup-*`
 *  events (tech-gui.md §4.2). Fire-and-forget — only an unknown host rejects here. */
export async function startKeySetup(hostName: string): Promise<void> {
  const res = await commands.startKeySetup(hostName);
  if (res.status === 'error') throw new Error(res.error.message);
}

/** Start (or restart) a host's tunnel; its progress arrives as `tunnel-status-changed`
 *  (tech-gui.md §4.2). Rejects an unknown host or one without port forwards. */
export async function tunnelStart(hostName: string): Promise<void> {
  const res = await commands.tunnelStart(hostName);
  if (res.status === 'error') throw new Error(res.error.message);
}

/** Stop a host's tunnel; a no-op when none runs. */
export async function tunnelStop(hostName: string): Promise<void> {
  const res = await commands.tunnelStop(hostName);
  if (res.status === 'error') throw new Error(res.error.message);
}

/** Paste into the focused terminal through the webview's own paste, for the Ctrl+Shift+V
 *  WebKitGTK misses under a non-Latin layout. */
export async function terminalPaste(): Promise<void> {
  const res = await commands.terminalPaste();
  if (res.status === 'error') throw new Error(res.error.message);
}

/** Minimize and close to the tray, or not; resolves to what this desktop allows. */
export async function setTrayBehavior(
  minimizeToTray: boolean,
  closeToTray: boolean
): Promise<TraySupportDto> {
  const res = await commands.setTrayBehavior(minimizeToTray, closeToTray);
  if (res.status === 'error') throw new Error(res.error.message);
  return res.data;
}

/** Force an immediate metric poll of every host (tech-gui.md §4.2). */
export async function refreshMetrics(): Promise<void> {
  const res = await commands.refreshMetrics();
  if (res.status === 'error') throw new Error(res.error.message);
}

/** Check GitHub for a newer release; `null` means up to date (tech-gui.md §4.2). */
export async function checkUpdate(): Promise<UpdateInfoDto | null> {
  const res = await commands.checkUpdate();
  if (res.status === 'error') throw new Error(res.error.message);
  return res.data;
}

/** Download and install the latest desktop bundle (tech-gui.md §4.3). Fully wired once
 *  Stage 5 configures the updater endpoints; until then it reports "not available yet". */
export async function installUpdate(): Promise<void> {
  const res = await commands.installUpdate();
  if (res.status === 'error') throw new Error(res.error.message);
}

/** Read the update-checker preferences from the shared config (tech-gui.md §4.3). */
export async function loadUpdateConfig(): Promise<UpdateConfigDto> {
  const res = await commands.loadUpdateConfig();
  if (res.status === 'error') throw new Error(res.error.message);
  return res.data;
}

/** Persist the update-checker preferences to the shared config (tech-gui.md §4.3). */
export async function saveUpdateConfig(config: UpdateConfigDto): Promise<void> {
  const res = await commands.saveUpdateConfig(config);
  if (res.status === 'error') throw new Error(res.error.message);
}

/** Decrypt an identity file with `passphrase` and cache it for this process. */
export async function unlockIdentity(keyPath: string, passphrase: string): Promise<void> {
  const res = await commands.unlockIdentity(keyPath, passphrase);
  if (res.status === 'error') throw new Error(res.error.message);
}

/** Answer a login's password prompt; `null` cancels the login. */
export async function answerPassword(requestId: number, password: string | null): Promise<void> {
  const res = await commands.answerPassword(requestId, password);
  if (res.status === 'error') throw new Error(res.error.message);
}

/**
 * The system clipboard's text, or `null` when it holds no text. The context
 * menu's Paste item reads it here: WKWebView/WebView2 deny
 * `navigator.clipboard.readText()` outside a real paste gesture.
 */
export async function readClipboard(): Promise<string | null> {
  const res = await commands.readClipboard();
  if (res.status === 'error') throw new Error(res.error.message);
  return res.data;
}

// --- API-server import (Settings → API servers) ------------------------------------------

/** Token self-check: reports whose token it is. */
export async function testApiServer(url: string, token: string): Promise<ApiPingDto> {
  const res = await commands.testApiServer(url, token);
  if (res.status === 'error') throw new Error(res.error.message);
  return res.data;
}

/** Every asset the token can see, all pages walked server-side. The shared
 *  `secretKey` opens the server's `enc1:` credential envelopes; an empty one
 *  passes plaintext fields through. */
export async function fetchApiAssets(
  url: string,
  token: string,
  secretKey?: string,
  nameFilter?: string
): Promise<ApiAssetBatchDto> {
  const res = await commands.fetchApiAssets(url, token, secretKey || null, nameFilter ?? null);
  if (res.status === 'error') throw new Error(res.error.message);
  return res.data;
}

/** Fuzzy search by name under a remote root, recursively — one `find` round
 *  trip beside the transfer queue. */
export async function sftpSearch(
  sessionId: number,
  root: string,
  fragment: string
): Promise<SearchHitDto[]> {
  const res = await commands.sftpSearch(sessionId, root, fragment);
  if (res.status === 'error') throw new Error(res.error.message);
  return res.data;
}

/** Lands one synced PEM key on disk (0600, atomic); returns the path the
 *  host's identityFile should point at. A refused write rejects. */
export async function saveSyncedKey(hostName: string, pem: string): Promise<string> {
  const res = await commands.saveSyncedKey(hostName, pem);
  if (res.status === 'error') throw new Error(res.error.message);
  return res.data;
}

/** Whether the OS starts Next-TD at login — the OS's own registry, never a
 *  remembered copy. */
export async function autostartIsEnabled(): Promise<boolean> {
  const res = await commands.autostartIsEnabled();
  if (res.status === 'error') throw new Error(res.error.message);
  return res.data;
}

export async function autostartEnable(): Promise<void> {
  const res = await commands.autostartEnable();
  if (res.status === 'error') throw new Error(res.error.message);
}

export async function autostartDisable(): Promise<void> {
  const res = await commands.autostartDisable();
  if (res.status === 'error') throw new Error(res.error.message);
}

/** Every command the token can see, all pages walked server-side. */
export async function fetchApiCommands(
  url: string,
  token: string,
  nameFilter?: string
): Promise<ApiCommandBatchDto> {
  const res = await commands.fetchApiCommands(url, token, nameFilter ?? null);
  if (res.status === 'error') throw new Error(res.error.message);
  return res.data;
}

/** Write the picked items as local hosts/snippets/db connections/SQL scripts
 *  (upsert by name; db connections come from database-protocol assets, SQL
 *  scripts from a db-kind server's commands). */
export async function importApiData(
  hosts: HostInputDto[],
  snippets: SnippetDto[],
  dbConnections: SqlConnectionInputDto[] = [],
  sqlScripts: SqlScriptDto[] = []
): Promise<ImportSummaryDto> {
  const res = await commands.importApiData(hosts, snippets, dbConnections, sqlScripts);
  if (res.status === 'error') throw new Error(res.error.message);
  return res.data;
}

// --- SQL client ----------------------------------------------------------------------------

/** Saved SQL connections from `dbconns.toml`; the password never crosses back. */
export async function sqlListConnections(): Promise<SqlConnectionDto[]> {
  const res = await commands.sqlListConnections();
  if (res.status === 'error') throw new Error(res.error.message);
  // `?? []`: a null payload degrades to "no connections" instead of crashing
  // every `$sqlConnections.length` in the screen.
  return res.data ?? [];
}

/** Upsert a connection. A blank password on an edit keeps the stored one. */
export async function sqlSaveConnection(input: SqlConnectionInputDto): Promise<SqlConnectionDto> {
  const res = await commands.sqlSaveConnection(input);
  if (res.status === 'error') throw new Error(res.error.message);
  return res.data;
}

/** Delete a saved connection; live query windows opened from it stay open. */
export async function sqlDeleteConnection(id: number): Promise<void> {
  const res = await commands.sqlDeleteConnection(id);
  if (res.status === 'error') throw new Error(res.error.message);
}

/** Connect with the form's values and report the server version, then close. */
export async function sqlTestConnection(input: SqlConnectionInputDto): Promise<string> {
  const res = await commands.sqlTestConnection(input);
  if (res.status === 'error') throw new Error(res.error.message);
  return res.data;
}

/** Open a saved connection; the returned handle ids every later SQL command. */
export async function sqlConnect(id: number): Promise<SqlConnectDto> {
  const res = await commands.sqlConnect(id);
  if (res.status === 'error') throw new Error(res.error.message);
  return res.data;
}

/** Close a live connection. Idempotent for an already-closed handle. */
export async function sqlDisconnect(handle: number): Promise<void> {
  const res = await commands.sqlDisconnect(handle);
  if (res.status === 'error') throw new Error(res.error.message);
}

/** Databases (MySQL) or schemas (PostgreSQL) of a live connection. */
export async function sqlListDatabases(handle: number): Promise<string[]> {
  const res = await commands.sqlListDatabases(handle);
  if (res.status === 'error') throw new Error(res.error.message);
  return res.data ?? [];
}

/** Switch the session's default database/schema (`USE` / `SET search_path`). */
export async function sqlUseDatabase(handle: number, database: string): Promise<void> {
  const res = await commands.sqlUseDatabase(handle, database);
  if (res.status === 'error') throw new Error(res.error.message);
}

/** Tables and views of one database/schema, for the metadata tree. */
export async function sqlListTables(handle: number, database: string): Promise<SqlTableDto[]> {
  const res = await commands.sqlListTables(handle, database);
  if (res.status === 'error') throw new Error(res.error.message);
  return res.data ?? [];
}

/** Columns of one table, for the metadata tree's third level. */
export async function sqlListColumns(
  handle: number,
  database: string,
  table: string
): Promise<SqlColumnDto[]> {
  const res = await commands.sqlListColumns(handle, database, table);
  if (res.status === 'error') throw new Error(res.error.message);
  return res.data ?? [];
}

/** Run **one** statement; split multi-statement input first (statementSplit). */
export async function sqlExecute(handle: number, sql: string): Promise<SqlResultDto> {
  const res = await commands.sqlExecute(handle, sql);
  if (res.status === 'error') throw new Error(res.error.message);
  return res.data;
}

/** Read the saved SQL scripts from `sqlscripts.toml` (the query window's
 *  library — commands synced from a db-kind API server land here). */
export async function sqlListScripts(): Promise<SqlScriptDto[]> {
  const res = await commands.sqlListScripts();
  if (res.status === 'error') throw new Error(res.error.message);
  return res.data ?? [];
}

/** Upsert one SQL script by name and persist the whole library. */
export async function sqlSaveScript(script: SqlScriptDto): Promise<void> {
  const res = await commands.sqlSaveScript(script);
  if (res.status === 'error') throw new Error(res.error.message);
}

/** Delete the SQL script named `name` and persist. */
export async function sqlDeleteScript(name: string): Promise<void> {
  const res = await commands.sqlDeleteScript(name);
  if (res.status === 'error') throw new Error(res.error.message);
}

/** Mirror one API server's whole script set: the local entries attributed to
 *  `origin` become exactly `scripts` — the server's current list, whole.
 *  Additions land, edits update in place, server-side deletions drop out
 *  here; other origins and hand-written (origin-less) scripts are untouched.
 *  The dashboard sync's contract — the import dialog's pick cargo is the
 *  non-removing twin. */
export async function sqlMirrorScripts(
  origin: string,
  scripts: SqlScriptDto[]
): Promise<SqlSyncCountsDto> {
  const res = await commands.sqlMirrorScripts(origin, scripts);
  if (res.status === 'error') throw new Error(res.error.message);
  return res.data;
}
