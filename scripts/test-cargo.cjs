// Test-only native Cargo runner. A suite builds each tool once, then still runs the
// real executable for every fixture. Never cache between Node processes: Cargo must
// recheck the source at the start of each suite. Artifact paths come from Cargo,
// including when CARGO_TARGET_DIR moves the outputs away from target/debug.
const { spawnSync } = require('node:child_process');
const { existsSync, readFileSync, realpathSync } = require('node:fs');
const { homedir } = require('node:os');
const { resolve, dirname, join, delimiter } = require('node:path');

const executables = new Map();

function exeSuffix() {
  return process.platform === 'win32' ? '.exe' : '';
}

function targetDebugBin(repoRoot, name, env = process.env) {
  const rawTarget = env.CARGO_TARGET_DIR;
  const targetDir = rawTarget ? resolve(repoRoot, rawTarget) : resolve(repoRoot, 'target');
  return resolve(targetDir, 'debug', name + exeSuffix());
}

function findCargoBinary(env = process.env) {
  if (env.CARGO) return env.CARGO;
  const home = (process.platform === 'win32' ? env.USERPROFILE : env.HOME) || homedir();
  const suffix = exeSuffix();
  const localCargo = resolve(home, '.cargo', 'bin', 'cargo' + suffix);
  if (existsSync(localCargo)) return localCargo;
  for (const dir of (env.PATH || '').split(delimiter).filter(Boolean)) {
    const candidate = join(dir, 'cargo' + suffix);
    if (existsSync(candidate)) return candidate;
  }
  return 'cargo';
}

function cargoSubprocessEnv(env = process.env) {
  const home = (process.platform === 'win32' ? env.USERPROFILE : env.HOME) || homedir();
  const cargoBinDir = resolve(home, '.cargo', 'bin');
  const extraDirs = process.platform === 'win32'
    ? [cargoBinDir]
    : [cargoBinDir, '/opt/homebrew/bin', '/usr/local/bin'];
  const combinedPath = [...extraDirs, env.PATH || ''].filter(Boolean).join(delimiter);
  return { ...env, PATH: combinedPath };
}

function findChromeBinary(env = process.env) {
  const override = env.CHROME_BIN || env.NEOFLASH_GATE_CHROME;
  if (override && existsSync(override)) return override;

  const staticCandidates = process.platform === 'win32'
    ? [
        env.PROGRAMFILES,
        env['PROGRAMFILES(X86)'],
        env.LOCALAPPDATA,
        'C:\\Program Files',
        'C:\\Program Files (x86)',
      ]
        .filter(Boolean)
        .flatMap(base => [
          join(base, 'Google', 'Chrome', 'Application', 'chrome.exe'),
          join(base, 'Chromium', 'Application', 'chrome.exe'),
          join(base, 'Microsoft', 'Edge', 'Application', 'msedge.exe'),
        ])
    : [
        '/Applications/Google Chrome.app/Contents/MacOS/Google Chrome',
        '/Applications/Chromium.app/Contents/MacOS/Chromium',
        '/Applications/Microsoft Edge.app/Contents/MacOS/Microsoft Edge',
        '/usr/bin/google-chrome',
        '/usr/bin/google-chrome-stable',
        '/usr/bin/chromium',
        '/usr/bin/chromium-browser',
        '/snap/bin/chromium',
      ];
  for (const candidate of staticCandidates) {
    if (existsSync(candidate)) return candidate;
  }

  const exeNames = process.platform === 'win32'
    ? ['chrome.exe', 'chromium.exe', 'msedge.exe']
    : ['google-chrome', 'google-chrome-stable', 'chromium', 'chromium-browser', 'chrome'];
  for (const dir of (env.PATH || '').split(delimiter).filter(Boolean)) {
    for (const exe of exeNames) {
      const candidate = join(dir, exe);
      if (existsSync(candidate)) return candidate;
    }
  }
  return null;
}

function findOpensslBinary(env = process.env) {
  if (env.OPENSSL_BIN && existsSync(env.OPENSSL_BIN)) return env.OPENSSL_BIN;
  const exe = process.platform === 'win32' ? 'openssl.exe' : 'openssl';
  for (const dir of (env.PATH || '').split(delimiter).filter(Boolean)) {
    const candidate = join(dir, exe);
    if (existsSync(candidate)) return candidate;
  }
  const staticCandidates = process.platform === 'win32'
    ? [
        'C:\\DevTools\\git\\usr\\bin\\openssl.exe',
        'C:\\DevTools\\git\\mingw64\\bin\\openssl.exe',
        join(env.PROGRAMFILES || 'C:\\Program Files', 'Git', 'usr', 'bin', 'openssl.exe'),
        join(env.PROGRAMFILES || 'C:\\Program Files', 'Git', 'mingw64', 'bin', 'openssl.exe'),
        join(env.PROGRAMFILES || 'C:\\Program Files', 'OpenSSL-Win64', 'bin', 'openssl.exe'),
      ]
    : ['/usr/bin/openssl', '/opt/homebrew/bin/openssl', '/usr/local/bin/openssl'];
  for (const candidate of staticCandidates) {
    if (existsSync(candidate)) return candidate;
  }
  return 'openssl';
}

function nativeConfig(cwd, env) {
  const directories = new Set();
  // Cargo searches cwd and its ancestors, plus CARGO_HOME. Check both lexical and
  // physical ancestors conservatively when the caller's cwd contains a symlink.
  let physical;
  try { physical = realpathSync(cwd); } catch { return null; }
  for (const start of [cwd, physical]) {
    let directory = start;
    while (true) {
      directories.add(resolve(directory, '.cargo'));
      const parent = dirname(directory);
      if (parent === directory) break;
      directory = parent;
    }
  }
  const home = (process.platform === 'win32' ? env.USERPROFILE : env.HOME) || homedir();
  directories.add(env.CARGO_HOME ? resolve(cwd, env.CARGO_HOME) : resolve(home, '.cargo'));
  const files = [];
  let deploymentTarget;
  for (const directory of directories) {
    for (const name of ['config', 'config.toml']) {
      const path = resolve(directory, name);
      let source;
      try { source = readFileSync(path, 'utf8'); } catch (error) {
        if (error.code === 'ENOENT') continue;
        return null;
      }
      const text = source.replace(/\r\n/g, '\n').trim();
      // This is an exact whitelist, not a partial TOML parser. Anything beyond
      // the repository's one env setting (including multiline target/rustflags,
      // includes and custom runners) stays with Cargo's own run semantics.
      if (text === '[env]\nMACOSX_DEPLOYMENT_TARGET = "15.0"') deploymentTarget = '15.0';
      else if (text !== '') return null;
      files.push([path, source]);
    }
  }
  // Cargo's [env] also applies to the executed program; the default is force=false.
  return { files, env: deploymentTarget && env.MACOSX_DEPLOYMENT_TARGET === undefined
    ? { ...env, MACOSX_DEPLOYMENT_TARGET: deploymentTarget } : env };
}

function nativeTool(args) {
  if (args[0] !== 'run') return null;
  const separator = args.indexOf('--');
  const buildArgs = args.slice(1, separator < 0 ? args.length : separator);
  let name, example;
  for (let i = 0; i < buildArgs.length; i++) {
    const arg = buildArgs[i];
    if (arg === '-p' || arg === '--package') name = buildArgs[++i];
    else if (arg === '--example') example = buildArgs[++i];
    else if (arg !== '--quiet' && arg !== '--locked') return null;
  }
  // Only these native tools are used by the workflow suite. Other Cargo commands
  // retain Cargo's own target/runner/profile semantics instead of guessing them.
  if (!(name === 'neoflash-export' && !example)
      && !(name === 'neoflash-script' && ['compile_batch', 'compile_project'].includes(example))) return null;
  if (!buildArgs.includes('--locked')) buildArgs.push('--locked');
  return { buildArgs, name: example || name, kind: example ? 'example' : 'bin',
    programArgs: separator < 0 ? [] : args.slice(separator + 1) };
}

function runCargo(cargo, args, options = {}) {
  const tool = nativeTool(args);
  const env = options.env || process.env;
  const cwd = resolve(options.cwd || process.cwd());
  const config = nativeConfig(cwd, env);
  // Cross targets, custom runners and dynamic Rust linking need Cargo's runtime
  // setup. The ordinary suite uses native, statically linked Rust tools.
  if (!tool || !config || env.CARGO_BUILD_TARGET || Object.keys(env).some(key => /^CARGO_TARGET_.*_RUNNER$/.test(key))
      || Object.entries(env).some(([key, value]) => /RUSTFLAGS$/.test(key) && /prefer-dynamic/.test(value || ''))
      || options.shell || options.stdio || options.encoding !== 'utf8') {
    // A fallback Cargo run can overwrite an artifact already cached for another
    // configuration. Never reuse that path when the caller switches back.
    executables.clear();
    return spawnSync(cargo, args, options);
  }
  const runOptions = { ...options, env: config.env };
  const key = JSON.stringify([cargo, cwd, tool.buildArgs, config.files,
    Object.entries(config.env).filter(([, value]) => value !== undefined).sort(([a], [b]) => a.localeCompare(b))]);
  let executable = executables.get(key);
  let diagnostics = '';
  if (!executable || !existsSync(executable)) {
    const build = spawnSync(cargo, ['build', ...tool.buildArgs, '--message-format=json'], {
      ...runOptions, input: undefined, encoding: 'utf8', maxBuffer: Math.max(options.maxBuffer || 0, 16 * 1024 * 1024),
    });
    diagnostics = build.stderr || '';
    for (const line of (build.stdout || '').split('\n')) {
      let message;
      try { message = JSON.parse(line); } catch { continue; }
      if (message.reason === 'compiler-message') diagnostics += message.message?.rendered || '';
      if (message.reason === 'compiler-artifact' && message.target?.name === tool.name
          && message.target.kind?.includes(tool.kind) && message.executable) executable = message.executable;
    }
    if (build.status !== 0 || !executable || !existsSync(executable)) {
      const stderr = diagnostics || `Cargo did not produce the ${tool.name} executable.\n`;
      return { ...build, status: build.status === 0 ? 1 : build.status,
        stdout: '', stderr, output: [null, '', stderr] };
    }
    // Different Rust flags can overwrite the same artifact path. Returning to an
    // earlier environment must rebuild, not reuse the newer environment's file.
    for (const [otherKey, path] of executables) {
      if (path === executable) executables.delete(otherKey);
    }
    executables.set(key, executable);
  }
  const result = spawnSync(executable, tool.programArgs, runOptions);
  if (diagnostics) {
    result.stderr = diagnostics + (result.stderr || '');
    result.output = [result.output?.[0] ?? null, result.stdout, result.stderr];
  }
  return result;
}

function killProcessTree(proc, signal = 'SIGTERM') {
  if (!proc) return;
  if (process.platform === 'win32' && proc.pid) {
    try {
      spawnSync('taskkill.exe', ['/PID', String(proc.pid), '/T', '/F'], {
        stdio: 'ignore',
        windowsHide: true,
      });
    } catch {}
  }
  try {
    proc.kill(signal);
  } catch {}
}

module.exports = {
  runCargo,
  targetDebugBin,
  findCargoBinary,
  cargoSubprocessEnv,
  findChromeBinary,
  findOpensslBinary,
  killProcessTree,
};
