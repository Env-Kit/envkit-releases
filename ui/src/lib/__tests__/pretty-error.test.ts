import i18n from 'i18next';
import { describe, expect, it } from 'vitest';
import { mentionsCmdAutoRun } from '../mysql-repair';
import { fromEnvironmentError, prettifyError } from '../pretty-error';
import { isAiAgentError } from '@shared/ai-agent';
import { errorToastIsReported } from '@shared/environment-errors';

describe('prettifyError', () => {
  it('a commit with no git identity keeps the commands the two-line tidy would cut', () => {
    const text = prettifyError(
      new Error(
        "Error invoking remote method 'envkit:sites:gitRun': Error: Author identity unknown\\n\\n*** Please tell me who you are.\\n\\nRun\\n\\n  git config --global user.email \"you@example.com\"\\n  git config --global user.name \"Your Name\"\\n\\nto set your account's default identity.\\nOmit --global to set the identity only in this repository.\\n\\nfatal: unable to auto-detect email address (got 'me@my-pc.(none)')",
      ),
    );
    expect(text).toContain('git config --global user.name "Your Name"');
    expect(text).toContain('git config --global user.email "you@example.com"');
    expect(text).toContain('Tools → Environment (PATH)');
    expect(text).not.toContain('me@my-pc');
    // Their machine setup: no "Our team has been notified" under it.
    expect(fromEnvironmentError(text)).toBe(true);
  });

  it('drops the Electron IPC prefix and the Error: that follows it', () => {
    expect(
      prettifyError(
        new Error(
          "Error invoking remote method 'envkit:sites:sleep': Error: fitness-saas is disabled, so it can't show the sleep page",
        ),
      ),
    ).toBe("fitness-saas is disabled, so it can't show the sleep page");
  });

  it('keeps the site name as written (no capitalising a lowercase name)', () => {
    expect(
      prettifyError("Error invoking remote method 'envkit:sites:sleep': Error: blog uses a custom vhost, so it can't show the sleep page"),
    ).toBe("blog uses a custom vhost, so it can't show the sleep page");
  });

  // The engine names the cause in its last paragraph; the window must not show only the program's
  // two lines above it.
  it.each([
    'server.dll is missing from the MariaDB install folder (an antivirus may have removed it). Reinstall it with Services → MariaDB → Diagnose & repair.',
    "mysqld.exe can't start (exit code: 0xc0000135): a DLL it needs could not be loaded.",
  ])('keeps the reason the engine adds after what the program printed: %s', (reason) => {
    const said = "mariadb setup failed (exit code: 1): ERROR: Can't write to mysqld's stdin\nFATAL ERROR: database creation failed";
    expect(prettifyError(`${said}\n\n${reason}`)).toBe(
      `Mariadb setup failed (exit code: 1): ERROR: Can't write to mysqld's stdin — FATAL ERROR: database creation failed — ${reason}`,
    );
  });

  it('keeps the whole data-folder hint, over the generic line its error text would give', () => {
    const hint =
      "MariaDB isn't allowed to write in its data folder (/home/u/.local/share/envkit/data/mariadb), although EnvKit can: the system is keeping the MariaDB server out of that folder, usually an AppArmor profile for /usr/sbin/mariadbd that only allows /var/lib/mysql (SELinux on Fedora/RHEL). Check with `sudo aa-status | grep -i mariadbd` and `sudo dmesg | grep -i apparmor` (DENIED lines naming mariadbd). To allow EnvKit's folder, add these two lines to /etc/apparmor.d/local/usr.sbin.mariadbd:\n  /home/u/.local/share/envkit/ r,\n  /home/u/.local/share/envkit/** rwk,\nthen run `sudo apparmor_parser -r /etc/apparmor.d/usr.sbin.mariadbd` and start MariaDB again.";
    const text = prettifyError(
      `mariadb setup failed (exit status: 1): mariadbd: Can't create/write to file './ddl_recovery.log' (Errcode: 13 "Permission denied")\nmariadbd: No such file or directory\n\n${hint}`,
    );
    expect(text.endsWith(hint)).toBe(true);
  });

  // A restore with a file of the site open said "Permission denied —
  // antivirus … run it as administrator" instead of the engine's own sentence.
  it.each([
    "Couldn't restore shop: its folder is in use (EPERM). Close editors, terminals and database or Git clients open in C:\\sites\\shop, then try again. Nothing was changed.",
    "Couldn't restore shop: its folder is in use (EACCES). Close editors, terminals and database or Git clients open in /home/u/shop, then try again. Nothing was changed.",
  ])('keeps an engine sentence that says what to do over the generic line for its code: %s', (said) => {
    expect(prettifyError(new Error(said))).toBe(said);
    // Still the user's machine: no "our team has been notified" under it.
    expect(errorToastIsReported(said)).toBe(false);
  });

  it.each([
    "This login can't write to the folder /srv/app, so EnvKit can't save .env safely: it writes a new file next to the old one first and then puts it in its place. Nothing was changed on the server. To save it from here, give this login write access to that folder on the server.",
    "/srv/app/.env was not saved. This login can't write to the file itself (Permission denied), and a new file in its place would belong to this login: its owner (user ID 33) could no longer read it. Nothing was changed on the server.",
  ])('keeps what a save on a server says: %s', (said) => {
    expect(prettifyError(said)).toBe(said);
  });

  it.each([
    'EPERM: operation not permitted, rename C:/a -> C:/b',
    'C:\\ProgramData\\envkit\\config.toml: Access is denied. (os error 5)',
    'could not write the file: Access is denied.',
    'npm ERR! code EPERM. The operation was rejected by your operating system.',
  ])('still words a bare permission error: %s', (raw) => {
    expect(prettifyError(raw)).toMatch(/^Permission denied — antivirus/);
  });

  // Same day: a database import that failed halfway said what became of the data in a paragraph
  // before the last one, and only the log had it.
  it('keeps every paragraph the engine adds after what the program printed', () => {
    const said = 'Failed to import database "two": ERROR 1064 (42000) at line 41: You have an error in your SQL syntax near \'INTO `items` VALUES\n(1,\'one\'),\n(2,\'two\')\' at line 1';
    const database =
      'Database "one" could not be put back as it was (ERROR 1205 (HY000): Lock wait timeout exceeded) and may be partly replaced: check it before you use it. A copy of it from before the restore is kept in C:\\ProgramData\\envkit\\snapshots\\mysql\\one\\20261223-120000.sql: restore it in Databases, under Snapshots of one.';
    const files = "The site's files are as they were before the restore.";
    const text = prettifyError(`${said}\n\n${database}\n\n${files}`);
    expect(text).toContain('ERROR 1064');
    expect(text.endsWith(`${database} ${files}`)).toBe(true);
    const undone = "The restore was undone: the site's files and databases are as they were before.";
    expect(prettifyError(`${said}\n\n${undone}`).endsWith(undone)).toBe(true);
  });

  it('still cuts a raw dump, also one with blank lines in it', () => {
    const dump = `first line\nsecond line\n\n${'more output\n'.repeat(30)}the end.`;
    expect(prettifyError(dump)).toBe('First line — second line');
    expect(prettifyError('push failed\nremote said no\n\nfatal: the remote end hung up.')).toBe('Push failed — remote said no');
  });

  it('strips a plain leading Error: (and still capitalises ordinary messages)', () => {
    expect(prettifyError('Error: x')).toBe('X');
    expect(prettifyError(new Error('Error: Error: something broke'))).toBe('Something broke');
  });

  it('still maps a FRIENDLY match behind the IPC prefix', () => {
    expect(
      prettifyError("Error invoking remote method 'envkit:services:start': Error: listen EADDRINUSE: address already in use :::80"),
    ).toBe('That port is already in use by another program. Close it or pick a different port.');
  });

  it('explains an Apache FcgidWrapper split on a spaced data folder instead of "file not found"', () => {
    // A real message.
    const raw =
      'Error: apache: exited with code 1\nAH00526: Syntax error on line 16 of C:/New folder/envkit/generated/apache/envkit-apache.conf:\r\nWrapper C:/New cannot be accessed: (720002)The system cannot find the file specified.';
    expect(prettifyError(raw)).toMatch(/contains a space.*path without spaces/);
    // A whole, missing php-cgi path is a plain not-found, not the space case.
    expect(
      prettifyError('Wrapper C:/envkit/php/php-cgi.exe cannot be accessed: (720002)The system cannot find the file specified.'),
    ).toBe('A required file or program couldn’t be found.');
  });

  // A real message, from Orchestrator.issueLetsEncrypt: a user's Cloudflare
  // token without DNS edit on the zone. Both the raw API form and the engine's hint.
  it('maps a rejected Cloudflare token to the actionable token hint', () => {
    const hint = /^Cloudflare rejected the API token: .*“Zone → DNS → Edit”/;
    expect(
      prettifyError(
        'Error: Cloudflare TXT create failed: [{"code":10000,"message":"Authentication error","documentation_url":"https://developers.cloudflare.com/api/resources/dns/subresources/records/methods/create"}]',
      ),
    ).toMatch(hint);
    expect(
      prettifyError(
        "Error invoking remote method 'envkit:sites:issueLetsEncrypt': Error: Cloudflare TXT create failed: the Cloudflare API token is invalid or lacks Zone → DNS → Edit permission for this domain's zone. Create a token with that permission (Cloudflare dashboard → My Profile → API Tokens) and paste it again.\n([{\"code\":10000,\"message\":\"Authentication error\"}])",
      ),
    ).toMatch(hint);
    // A non-auth Cloudflare failure keeps its own message.
    expect(
      prettifyError('Error: Cloudflare TXT create failed: [{"code":81058,"message":"An identical record already exists."}]'),
    ).toMatch(/^Cloudflare TXT create failed: \[\{"code":81058/);
  });

  it('falls back for empty input', () => {
    expect(prettifyError('')).toBe('Something went wrong.');
  });

  // Real Windows Server 2022 run: PostgreSQL's AutoRun refusal carries a
  // [diag] line quoting the probe output; it must not turn into "file not found",
  // or the service page loses the message that names the key (and the Fix button).
  it('keeps an engine message whose [diag] line quotes a not-found text', () => {
    const raw =
      "Error invoking remote method 'envkit:service:start': Error: postgres: PostgreSQL can't create its data folder because cmd.exe's AutoRun is broken. The command in HKEY_CURRENT_USER\\Software\\Microsoft\\Command Processor\\AutoRun prints an error every time cmd.exe starts.\n" +
      '[diag] dataDirLoc=LOCALAPPDATA; elevated=yes; comSpecProbe=autorun-output:"The system cannot find the path specified."';
    const msg = prettifyError(raw);
    expect(msg).toMatch(/Command Processor\\AutoRun/);
    expect(msg).not.toMatch(/\[diag\]|couldn’t be found/);
  });

  // install-db's own stderr still says "The system cannot find the
  // path specified." beside the AutoRun explanation. notFound must not win,
  // or the service page loses the text the Fix cmd AutoRun button keys on.
  it('keeps the AutoRun explanation when install-db stderr also says the path was not found', () => {
    const raw = [
      'mysql: MariaDB install-db failed:',
      'MariaDB can\'t create its data folder because cmd.exe\'s AutoRun is broken. Click "Fix cmd AutoRun" next to this message. The command in HKEY_CURRENT_USER\\Software\\Microsoft\\Command Processor\\AutoRun prints an error every time cmd.exe starts.',
      '[diag] dataDirLoc=LOCALAPPDATA; elevated=yes; comSpecProbe=autorun-output:"The system cannot find the path specified."',
      'The system cannot find the path specified.',
      'FATAL ERROR: database creation failed',
    ].join('\n');
    const msg = prettifyError(raw);
    expect(msg).toMatch(/because cmd\.exe's AutoRun is broken/);
    expect(msg).toMatch(/Command Processor\\AutoRun/);
    expect(mentionsCmdAutoRun(msg)).toBe(true);
    expect(msg).not.toMatch(/required file/);
  });

  it('still maps a real not-found error that comes with a [diag] line', () => {
    expect(prettifyError('Error: spawn C:\\x\\pg_ctl.exe ENOENT\r\n[diag] pgCtl=no')).toBe('A required file or program couldn’t be found.');
  });

  it('translates the friendly text and the fallback through i18next', async () => {
    await i18n.init({
      lng: 'de',
      resources: {
        de: { translation: { ux: { error: { generic: 'Fehler.', diskFull: 'Platte voll.' } } } },
      },
    });
    expect(prettifyError('')).toBe('Fehler.');
    expect(prettifyError('ENOSPC: no space left on device')).toBe('Platte voll.');
  });
});

// The AI features' toast/dialog key the "Open AI page" link and the
// missing "team notified" line off the prettified text.
describe('prettifyError — AI agent errors', () => {
  const ipc = (m: string) => new Error(`Error invoking remote method 'envkit:sites:generateCommitMessage': Error: ${m}`);

  it('keeps the no-agent message whole, so the AI page link still shows', () => {
    const msg = 'No AI agent is connected. Install Claude Code, Codex or OpenCode, then pick it on the AI page (AI → Connect).';
    const out = prettifyError(ipc(msg));
    expect(out).toBe(msg);
    expect(isAiAgentError(out)).toBe(true);
    expect(errorToastIsReported(out)).toBe(false);
  });

  it("doesn't swap an agent failure for a generic network/permission line", () => {
    for (const reason of ['stream error: network error; retrying', 'EACCES: permission denied, open /x', 'Claude Code is not logged in. Run `claude` and use /login.']) {
      const out = prettifyError(ipc(`Codex could not answer: ${reason}`));
      expect(out, reason).toBe(`Codex could not answer: ${reason}`);
      expect(isAiAgentError(out)).toBe(true);
      expect(errorToastIsReported(out)).toBe(false);
    }
  });
});

describe('a dev script whose tool is not installed', () => {
  it('shows the install command, not just the shell complaint', () => {
    const shown = prettifyError(
      `Error invoking remote method 'envkit:start': Error: Dev server (app): the project's script runs nodemon, which isn't installed in this project. Run "npm install -D nodemon" in the project folder (or "npm install" if package.json already lists it), then start the site again.\nexited with code 1\n'nodemon' is not recognized as an internal or external command,`,
    );
    expect(shown).toContain('npm install -D nodemon');
    expect(shown).toContain('then start the site again');
  });
});

it('says a file in the backup that fails its checksum as a damaged backup, without the temporary path', () => {
  const shown = prettifyError(String.raw`Couldn't unpack files/a.bin from the backup (C:\s\shop.restore-tmp-5\a.bin: Invalid checksum). Nothing was changed.`);
  expect(shown).toContain('damaged or incomplete');
  expect(shown).not.toContain('restore-tmp');
  expect(prettifyError(String.raw`Couldn't unpack files/a.bin from the backup (C:\s\a.bin: The device is not ready.). Nothing was changed.`)).not.toContain('damaged');
});

it('writes the name of a service as the rest of the app does', () => {
  expect(prettifyError("mariadb exited while starting (exit code: 1): unknown variable 'x=1'")).toMatch(/^MariaDB exited/);
  expect(prettifyError('redis exited while starting (exit code: 1): bad value')).toMatch(/^Redis exited/);
});

it('says why a share did not start or was stopped, in the words of the window', () => {
  const build = 'Vite is running, but its files are not public. Build them first: npm run build';
  expect(prettifyError(build)).toBe(build);
  const reason = String.raw`EnvKit can't read D:\shop\.env, so it doesn't know which developer pages to hide from visitors. Check that it is there and that no other program holds it, then share again.`;
  for (const said of [reason, `The share was stopped. ${reason}`]) {
    expect(prettifyError(said)).toMatch(/^EnvKit can’t read the project’s folder or its \.env file/);
  }
  // The other reasons stay as the engine words them.
  const disabled = "The share was stopped. This site is disabled, so no vhost answers for it and a shared link would open EnvKit's local overview instead. Enable the site, then share it.";
  expect(prettifyError(disabled)).toBe(disabled);
});

// A toast has room for a few hundred characters; what to do about a failure is at the end.
describe('a message longer than a toast', () => {
  // The engine's own message (sites/worktree.rs explain_long_path) for a 208-character path.
  const file = `app/${'very-long-folder-name/'.repeat(8)}TheLastFileName.php`.padStart(208, 'x');
  const advice = "To allow long paths in this repository, run this in the site's folder, then try again: git config core.longpaths true";
  const longPath = `Git could not check out this branch: with the worktree's folder in front, a path in it is longer than Git for Windows allows by default: ${file}\n${advice}`;

  it('keeps what failed, the file name and the whole command', () => {
    expect(file).toHaveLength(208);
    const shown = prettifyError(new Error(longPath));
    expect(shown.startsWith('Git could not check out this branch:')).toBe(true);
    expect(shown.endsWith(`/TheLastFileName.php — ${advice}`)).toBe(true);
    expect(shown.length).toBeLessThanOrEqual(300);
  });

  it('keeps a command whole when the cut falls right before it', () => {
    const command = `git -C /${'a'.repeat(162)} config core.longpaths true`;
    expect(command).toHaveLength(197);
    const shown = prettifyError(`Checkout failed: ${'p'.repeat(220)}\n${command}`);
    expect(shown.endsWith(` … ${command}`)).toBe(true);
    expect(shown.length).toBeLessThanOrEqual(300);
  });

  it('still caps a long stderr dump', () => {
    const dump = `error: ${'compiler output '.repeat(400)}\n${'more output '.repeat(400)}\n${'even more\n'.repeat(400)}`;
    const shown = prettifyError(dump);
    expect(shown.length).toBeLessThanOrEqual(300);
    expect(shown.startsWith('Compiler output')).toBe(true);
    expect(shown).toContain(' … ');
    expect(prettifyError('x'.repeat(5000)).length).toBeLessThanOrEqual(300);
  });

  it('leaves a message that fits as it is', () => {
    const fits = 'y'.repeat(300);
    expect(prettifyError(fits)).toBe(`Y${fits.slice(1)}`);
  });
});
