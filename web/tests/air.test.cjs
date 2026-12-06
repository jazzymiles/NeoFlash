// End-to-end verification of ActionScript 3 AIR runtime classes (web/air.js)
// backed by the shared Rust AirKernel in WASM (crates/neoflash-core/src/as3_air.rs).
const assert = require('node:assert/strict');
const test = require('node:test');
const fs = require('node:fs');
const path = require('node:path');
const vm = require('node:vm');

const NeoFlashEvents = require('../events.js');
const NeoFlashByteArray = require('../byte-array.js');
const NeoFlashAMF = require('../amf.js');
const NeoFlashGeom = require('../geom.js');
const NeoFlashGeom3D = require('../geom3d.js');
const NeoFlashXML = require('../xml.js');
const NeoFlashStage = require('../stage.js');
const NeoFlashNet = require('../net.js');
const NeoFlashBitmap = require('../bitmap.js');
const NeoFlashAIR = require('../air.js');

const runtimeDir = path.resolve(__dirname, '../../target/web-runtime');
const wasmContext = vm.createContext({
  TextEncoder,
  TextDecoder,
  WebAssembly,
  console,
  URL,
  Request,
  Response,
});
vm.runInContext(fs.readFileSync(path.join(runtimeDir, 'neoflash_web.js'), 'utf8'), wasmContext);
const wasm = vm.runInContext('NeoFlashWasm', wasmContext);
wasmContext.wasmBytes = fs.readFileSync(path.join(runtimeDir, 'neoflash_web_bg.wasm'));
const ready = vm.runInContext('NeoFlashWasm({module_or_path: wasmBytes})', wasmContext);

function createAirHarness(customProject = {}) {
  const queue = [];
  function flushTasks() {
    let guard = 0;
    while (queue.length > 0) {
      if (++guard > 500) throw new Error('Async task queue did not settle');
      const task = queue.shift();
      task();
    }
  }

  let geom2d;
  const geom3d = NeoFlashGeom3D.create(wasm, { getPoint: () => geom2d.Point });
  geom2d = NeoFlashGeom.create(wasm, { getVector3D: () => geom3d.Vector3D });

  const binary = NeoFlashByteArray.create({ wasm });
  const dummyProject = {
    format_version: 1,
    name: customProject.name || 'AIR Test App',
    width: customProject.width || 800,
    height: customProject.height || 600,
    fps: 24,
    background: [255, 255, 255, 255],
    root: 'root',
    symbols: [
      {
        id: 'root',
        name: 'Main',
        kind: 'movie_clip',
        timeline: {
          frame_count: 1,
          layers: [
            {
              id: 'l1',
              name: 'Layer 1',
              visible: true,
              locked: false,
              keyframes: [{ frame: 0, elements: [], label: '', tween: null }],
            },
          ],
          scripts: [],
        },
      },
    ],
  };
  const player = new wasm.WebPlayer(JSON.stringify(dummyProject));
  const amf = NeoFlashAMF.create({
    binary,
    encode: (fmt, graph) => player.amf_encode(fmt, graph),
    decode: (fmt, bytes) => player.amf_decode(fmt, bytes),
    getProgram: () => null,
    isUnsupported: () => false,
  });
  binary.setObjectCodec(amf);

  const eventFamilies = NeoFlashEvents.createFamilies(wasm, {
    isByteArray: v => binary.ByteArray.__nfIs(v),
    requestRender: () => {},
  });
  const allEvents = { ...NeoFlashEvents, ...eventFamilies };
  const net = NeoFlashNet.create({
    events: allEvents,
    binary,
    resources: customProject.resources || [],
  });
  const xml = NeoFlashXML.create({
    parseLegacy: src => wasm.parse_as2_xml_json(src),
    namespaceLookup: (anc, val, rev) =>
      JSON.parse(wasm.as2_xml_namespace_json(JSON.stringify(anc), val, rev)),
    parse: src => wasm.parse_xml_json(src),
    net,
  });

  const stageHub = NeoFlashEvents.create({ alive: () => true, parentOf: () => null });
  const stageHost = NeoFlashStage.create({
    events: stageHub,
    width: dummyProject.width,
    height: dummyProject.height,
    frameRate: 24,
  });
  const bitmap = NeoFlashBitmap.create({
    player,
    geometry: geom2d,
    getBinary: () => binary,
  });

  const air = NeoFlashAIR.create({
    wasm,
    events: allEvents,
    eventFamilies,
    binary,
    geometry: geom2d,
    net,
    getBitmap: () => bitmap,
    getXML: () => xml.XML,
    getStage: () => stageHost.stage,
    getViewportSize: () => [dummyProject.width, dummyProject.height],
    project: {
      name: dummyProject.name,
      width: dummyProject.width,
      height: dummyProject.height,
      resources: customProject.resources || [],
    },
    schedule: fn => queue.push(fn),
  });

  return {
    air,
    B: air.builtins,
    binary,
    bitmap,
    geom: geom2d,
    xml,
    net,
    events: allEvents,
    eventFamilies,
    stage: stageHost.stage,
    flushTasks,
    dispose() {
      air.dispose();
      bitmap.dispose();
      stageHost.dispose();
      net.dispose();
      xml.dispose();
      binary.dispose();
      player.free();
    },
  };
}

test('flash.filesystem: virtual roots, app:/ read-only protection, directory operations, and FileStream IDataInput/IDataOutput', async () => {
  await ready;
  const embeddedBytes = Buffer.from('bundled-asset-payload', 'utf8').toString('base64');
  const h = createAirHarness({
    name: 'Filesystem Verification',
    resources: [{ path: 'assets/manifest.txt', data_base64: embeddedBytes }],
  });
  try {
    const File = h.B['flash.filesystem.File'];
    const FileMode = h.B['flash.filesystem.FileMode'];
    const FileStream = h.B['flash.filesystem.FileStream'];
    const StorageVolumeInfo = h.B['flash.filesystem.StorageVolumeInfo'];

    assert.equal(File.applicationDirectory.url, 'app:/');
    assert.equal(File.applicationStorageDirectory.url, 'app-storage:/');
    assert.ok(File.cacheDirectory.exists);
    assert.ok(File.userDirectory.exists);
    assert.ok(File.documentsDirectory.exists);
    assert.ok(File.desktopDirectory.exists);
    assert.equal(File.getRootDirectories().length, 1);
    assert.equal(File.getRootDirectories()[0].nativePath, '/');

    const bundled = File.applicationDirectory.resolvePath('assets/manifest.txt');
    assert.equal(bundled.exists, true);
    assert.equal(bundled.isDirectory, false);
    assert.equal(bundled.name, 'manifest.txt');
    assert.equal(bundled.extension, 'txt');
    assert.equal(bundled.size, 21);

    const fsRead = new FileStream();
    assert.equal(h.air.isDataInput(fsRead), true);
    assert.equal(h.air.isDataOutput(fsRead), true);
    fsRead.open(bundled, FileMode.READ);
    assert.equal(fsRead.bytesAvailable, 21);
    assert.equal(fsRead.readUTFBytes(21), 'bundled-asset-payload');
    assert.throws(() => fsRead.readByte(), err => err.name === 'EOFError');
    fsRead.close();

    assert.throws(
      () => bundled.deleteFile(),
      err => err.name === 'SecurityError',
      'app:/ must reject mutations'
    );
    assert.throws(
      () => new FileStream().open(bundled, FileMode.WRITE),
      err => err.name === 'SecurityError'
    );

    const workDir = File.applicationStorageDirectory.resolvePath('workspace/sub');
    assert.equal(workDir.exists, false);
    workDir.createDirectory();
    assert.equal(workDir.exists, true);
    assert.equal(workDir.isDirectory, true);

    const binFile = workDir.resolvePath('record.bin');
    const fsOut = new FileStream();
    fsOut.open(binFile, FileMode.WRITE);
    fsOut.writeBoolean(true);
    fsOut.writeByte(-12);
    fsOut.writeShort(12345);
    fsOut.writeInt(-987654);
    fsOut.writeUnsignedInt(0xdeadbeef);
    fsOut.writeDouble(3.25);
    fsOut.writeUTF('AIR binary');
    fsOut.writeObject({ tag: 'amf', score: 99 });
    fsOut.close();

    assert.equal(binFile.exists, true);
    assert.ok(binFile.size > 20);

    const fsIn = new FileStream();
    fsIn.open(binFile, FileMode.READ);
    assert.equal(fsIn.readBoolean(), true);
    assert.equal(fsIn.readByte(), -12);
    assert.equal(fsIn.readShort(), 12345);
    assert.equal(fsIn.readInt(), -987654);
    assert.equal(fsIn.readUnsignedInt(), 0xdeadbeef);
    assert.equal(fsIn.readDouble(), 3.25);
    assert.equal(fsIn.readUTF(), 'AIR binary');
    assert.deepEqual(fsIn.readObject(), { tag: 'amf', score: 99 });
    fsIn.close();

    const txtFile = workDir.resolvePath('log.txt');
    const fsUpd = new FileStream();
    fsUpd.open(txtFile, FileMode.WRITE);
    fsUpd.writeUTFBytes('HelloWorld12345');
    fsUpd.position = 10;
    fsUpd.truncate();
    fsUpd.close();
    assert.equal(txtFile.size, 10);

    fsUpd.open(txtFile, FileMode.APPEND);
    fsUpd.writeUTFBytes('!');
    fsUpd.close();
    fsUpd.open(txtFile, FileMode.READ);
    assert.equal(fsUpd.readUTFBytes(fsUpd.bytesAvailable), 'HelloWorld!');
    fsUpd.close();

    assert.equal(workDir.getRelativePath(txtFile), 'log.txt');
    assert.equal(txtFile.getRelativePath(File.applicationStorageDirectory, true), '../../..');

    const copyDir = File.applicationStorageDirectory.resolvePath('backup');
    workDir.copyTo(copyDir, true);
    assert.equal(copyDir.resolvePath('log.txt').exists, true);

    const movedFile = copyDir.resolvePath('renamed.txt');
    copyDir.resolvePath('log.txt').moveTo(movedFile, false);
    assert.equal(movedFile.exists, true);
    assert.equal(copyDir.resolvePath('log.txt').exists, false);

    const listing = copyDir.getDirectoryListing();
    assert.equal(listing.length, 2);

    let asyncListed = null;
    copyDir.addEventListener('directoryListing', ev => {
      asyncListed = ev.files.map(f => f.name).sort();
    });
    copyDir.getDirectoryListingAsync();
    h.flushTasks();
    assert.deepEqual(asyncListed, ['record.bin', 'renamed.txt']);

    let asyncOpened = false;
    const fsAsync = new FileStream();
    fsAsync.addEventListener('complete', () => {
      asyncOpened = true;
    });
    fsAsync.openAsync(movedFile, FileMode.READ);
    h.flushTasks();
    assert.equal(asyncOpened, true);
    assert.equal(fsAsync.readUTFBytes(fsAsync.bytesAvailable), 'HelloWorld!');
    fsAsync.close();

    let loadedComplete = false;
    movedFile.addEventListener('complete', () => {
      loadedComplete = true;
    });
    movedFile.load();
    h.flushTasks();
    assert.equal(loadedComplete, true);
    assert.equal(movedFile.data.readUTFBytes(movedFile.data.bytesAvailable), 'HelloWorld!');

    const tmpFile = File.createTempFile();
    const tmpDir = File.createTempDirectory();
    assert.equal(tmpFile.exists, true);
    assert.equal(tmpDir.exists, true);
    tmpFile.deleteFile();
    tmpDir.deleteDirectory(true);
    assert.equal(tmpFile.exists, false);
    assert.equal(tmpDir.exists, false);

    assert.throws(() => copyDir.deleteDirectory(false), /not empty/i);
    copyDir.deleteDirectory(true);
    assert.equal(copyDir.exists, false);

    const volumes = StorageVolumeInfo.storageVolumeInfo.getStorageVolumes();
    assert.equal(volumes.length, 3);
    assert.equal(volumes[0].isWritable, false);
    assert.equal(volumes[1].isWritable, true);
  } finally {
    h.dispose();
  }
});

test('flash.desktop & flash.display: Clipboard, NativeDragManager, NativeApplication, Screen, NativeMenu, NativeWindow, and Stage AIR members', async () => {
  await ready;
  const h = createAirHarness({ name: 'My AIR Workbench', width: 960, height: 640 });
  try {
    const Clipboard = h.B['flash.desktop.Clipboard'];
    const ClipboardFormats = h.B['flash.desktop.ClipboardFormats'];
    const ClipboardTransferMode = h.B['flash.desktop.ClipboardTransferMode'];
    const NativeDragManager = h.B['flash.desktop.NativeDragManager'];
    const NativeDragOptions = h.B['flash.desktop.NativeDragOptions'];
    const NativeDragActions = h.B['flash.desktop.NativeDragActions'];
    const NativeApplication = h.B['flash.desktop.NativeApplication'];
    const NativeProcess = h.B['flash.desktop.NativeProcess'];
    const NativeProcessStartupInfo = h.B['flash.desktop.NativeProcessStartupInfo'];
    const Updater = h.B['flash.desktop.Updater'];
    const Screen = h.B['flash.display.Screen'];
    const NativeMenu = h.B['flash.display.NativeMenu'];
    const NativeMenuItem = h.B['flash.display.NativeMenuItem'];
    const NativeWindow = h.B['flash.display.NativeWindow'];
    const NativeWindowInitOptions = h.B['flash.display.NativeWindowInitOptions'];
    const NativeWindowType = h.B['flash.display.NativeWindowType'];
    const NativeWindowSystemChrome = h.B['flash.display.NativeWindowSystemChrome'];
    const NativeWindowDisplayState = h.B['flash.display.NativeWindowDisplayState'];
    const StageOrientation = h.B['flash.display.StageOrientation'];

    assert.equal(Clipboard.supportsFilePromise, true);
    const cb = Clipboard.generalClipboard;
    cb.clear();
    const payload = { label: 'item', count: 3 };
    assert.equal(cb.setData(ClipboardFormats.TEXT_FORMAT, 'plain text'), true);
    assert.equal(cb.setData('custom:obj', payload, true), true);
    let lazyCalls = 0;
    assert.equal(
      cb.setDataHandler(ClipboardFormats.URL_FORMAT, () => {
        lazyCalls++;
        return 'https://example.invalid/air';
      }),
      true
    );
    assert.equal(cb.hasFormat(ClipboardFormats.TEXT_FORMAT), true);
    assert.equal(cb.getData(ClipboardFormats.URL_FORMAT), 'https://example.invalid/air');
    assert.equal(lazyCalls, 1);

    const orig = cb.getData('custom:obj', ClipboardTransferMode.ORIGINAL_ONLY);
    const cloned = cb.getData('custom:obj', ClipboardTransferMode.CLONE_ONLY);
    assert.equal(orig, payload);
    assert.notEqual(cloned, payload);
    assert.deepEqual(cloned, payload);

    const initiator = new h.events.EventDispatcher();
    const dropTarget = new h.events.EventDispatcher();
    const dragEvents = [];
    initiator.addEventListener('nativeDragStart', ev => {
      dragEvents.push(['start', ev.dropAction]);
      NativeDragManager.acceptDragDrop(dropTarget);
      NativeDragManager.dropAction = NativeDragActions.MOVE;
    });
    dropTarget.addEventListener('nativeDragDrop', ev => {
      dragEvents.push([
        'drop',
        ev.clipboard.getData(ClipboardFormats.TEXT_FORMAT),
        ev.dropAction,
      ]);
    });
    initiator.addEventListener('nativeDragComplete', ev => {
      dragEvents.push(['complete', ev.dropAction]);
    });
    const dragOpts = new NativeDragOptions();
    dragOpts.allowLink = false;
    NativeDragManager.doDrag(initiator, cb, null, null, dragOpts);
    assert.equal(NativeDragManager.isDragging, true);
    h.flushTasks();
    assert.equal(NativeDragManager.isDragging, false);
    assert.deepEqual(dragEvents, [
      ['start', 'copy'],
      ['drop', 'plain text', 'move'],
      ['complete', 'move'],
    ]);

    const app = NativeApplication.nativeApplication;
    assert.equal(app.applicationID, 'org.neoflash.my-air-workbench');
    const desc = app.applicationDescriptor;
    const airUri = 'http://ns.adobe.com/air/application/32.0';
    assert.equal(desc.localName(), 'application');
    assert.equal(desc.child(new h.xml.QName(airUri, 'id')).toString(), 'org.neoflash.my-air-workbench');
    assert.equal(desc.child(new h.xml.QName(airUri, 'filename')).toString(), 'My AIR Workbench');
    assert.equal(app.icon.width, 128);
    assert.throws(
      () => {
        app.idleThreshold = 1;
      },
      err => err.name === 'ArgumentError'
    );
    app.idleThreshold = 60;
    assert.equal(app.idleThreshold, 60);
    assert.throws(
      () => {
        app.startAtLogin = true;
      },
      err => err.name === 'IllegalOperationError'
    );

    assert.equal(NativeProcess.isSupported, false);
    const procInfo = new NativeProcessStartupInfo();
    procInfo.arguments = ['--version'];
    assert.deepEqual(Array.from(procInfo.arguments), ['--version']);
    assert.throws(
      () => new NativeProcess().start(procInfo),
      err => err.name === 'IllegalOperationError'
    );
    assert.equal(Updater.isSupported, false);
    assert.throws(
      () => new Updater().update(null, '2.0'),
      err => err.name === 'IllegalOperationError'
    );

    const mainScreen = Screen.mainScreen;
    assert.ok(mainScreen.bounds.width >= 960);
    assert.equal(Screen.screens.length, 1);
    assert.equal(Screen.getScreensForRectangle(new h.geom.Rectangle(10, 10, 50, 50)).length, 1);

    const rootMenu = new NativeMenu();
    const fileSub = new NativeMenu();
    const openItem = new NativeMenuItem('Open', false);
    openItem.name = 'openCmd';
    openItem.keyEquivalent = 'o';
    fileSub.addItem(openItem);
    rootMenu.addSubmenu(fileSub, 'File');
    assert.equal(rootMenu.numItems, 1);
    assert.equal(fileSub.parent, rootMenu);
    assert.equal(fileSub.getItemByName('openCmd'), openItem);
    assert.throws(
      () => {
        openItem.submenu = rootMenu;
      },
      err => err.name === 'ArgumentError',
      'NativeMenu must reject ancestor cycles'
    );
    const clonedMenu = rootMenu.clone();
    assert.equal(clonedMenu.numItems, 1);
    assert.notEqual(clonedMenu.getItemAt(0), rootMenu.getItemAt(0));

    const mainWin = h.stage.nativeWindow;
    assert.equal(mainWin, app.activeWindow);
    assert.equal(mainWin.title, 'My AIR Workbench');

    assert.throws(
      () => {
        const bad = new NativeWindowInitOptions();
        bad.transparent = true;
        bad.systemChrome = NativeWindowSystemChrome.STANDARD;
        return new NativeWindow(bad);
      },
      err => err.name === 'ArgumentError'
    );

    const childOpts = new NativeWindowInitOptions();
    childOpts.type = NativeWindowType.UTILITY;
    childOpts.systemChrome = NativeWindowSystemChrome.NONE;
    childOpts.transparent = true;
    childOpts.owner = mainWin;
    const childWin = new NativeWindow(childOpts);
    assert.equal(mainWin.listOwnedWindows().length, 1);

    const winEvents = [];
    childWin.addEventListener('move', ev =>
      winEvents.push(['move', ev.afterBounds.x, ev.afterBounds.y])
    );
    childWin.addEventListener('resize', ev =>
      winEvents.push(['resize', ev.afterBounds.width, ev.afterBounds.height])
    );
    childWin.bounds = new h.geom.Rectangle(40, 50, 500, 360);
    assert.deepEqual(winEvents, [
      ['move', 40, 50],
      ['resize', 500, 360],
    ]);

    let blockNextStateChange = true;
    childWin.addEventListener('displayStateChanging', ev => {
      if (blockNextStateChange) ev.preventDefault();
    });
    childWin.minimize();
    assert.equal(childWin.displayState, NativeWindowDisplayState.NORMAL);
    blockNextStateChange = false;
    childWin.minimize();
    assert.equal(childWin.displayState, NativeWindowDisplayState.MINIMIZED);
    childWin.restore();
    assert.equal(childWin.displayState, NativeWindowDisplayState.NORMAL);

    const orientLog = [];
    h.stage.addEventListener('orientationChanging', ev => {
      orientLog.push(['changing', ev.beforeOrientation, ev.afterOrientation]);
    });
    h.stage.addEventListener('orientationChange', ev => {
      orientLog.push(['changed', ev.beforeOrientation, ev.afterOrientation]);
    });
    h.stage.setOrientation(StageOrientation.ROTATED_RIGHT);
    assert.equal(h.stage.orientation, StageOrientation.ROTATED_RIGHT);
    assert.deepEqual(orientLog, [
      ['changing', 'default', 'rotatedRight'],
      ['changed', 'default', 'rotatedRight'],
    ]);

    let preventExit = true;
    app.addEventListener('exiting', ev => {
      if (preventExit) ev.preventDefault();
    });
    app.exit();
    assert.equal(childWin.closed, false);
    preventExit = false;
    app.exit();
    assert.equal(childWin.closed, true);
    assert.equal(mainWin.closed, true);
  } finally {
    h.dispose();
  }
});

test('flash.data: EncryptedLocalStore, relational SQL engine, transactions, savepoints, joins, aggregates, schema, prefetch, async mode, and VFS persistence', async () => {
  await ready;
  const h = createAirHarness({ name: 'SQL Suite' });
  try {
    const EncryptedLocalStore = h.B['flash.data.EncryptedLocalStore'];
    const File = h.B['flash.filesystem.File'];
    const SQLConnection = h.B['flash.data.SQLConnection'];
    const SQLStatement = h.B['flash.data.SQLStatement'];
    const SQLMode = h.B['flash.data.SQLMode'];
    const SQLTableSchema = h.B['flash.data.SQLTableSchema'];
    const SQLError = h.B['flash.errors.SQLError'];

    assert.equal(EncryptedLocalStore.isSupported, true);
    const ba = new h.binary.ByteArray();
    ba.writeUTFBytes('els-value-42');
    EncryptedLocalStore.setItem('token', ba);
    const outBa = EncryptedLocalStore.getItem('token');
    assert.equal(outBa.readUTFBytes(outBa.bytesAvailable), 'els-value-42');
    EncryptedLocalStore.removeItem('token');
    assert.equal(EncryptedLocalStore.getItem('token'), null);

    const dbFile = File.applicationStorageDirectory.resolvePath('data/store.sqlite');
    const conn = new SQLConnection();
    const sqlUpdates = [];
    conn.addEventListener('insert', ev => sqlUpdates.push([ev.type, ev.table, ev.rowID]));
    conn.addEventListener('update', ev => sqlUpdates.push([ev.type, ev.table, ev.rowID]));
    conn.addEventListener('delete', ev => sqlUpdates.push([ev.type, ev.table, ev.rowID]));

    conn.open(dbFile, SQLMode.CREATE);
    assert.equal(conn.connected, true);

    const exec = (sql, params = {}, itemClass = null) => {
      const st = new SQLStatement();
      st.sqlConnection = conn;
      st.text = sql;
      st.itemClass = itemClass;
      Object.assign(st.parameters, params);
      st.execute();
      return st.getResult();
    };

    exec(
      'CREATE TABLE departments (id INTEGER PRIMARY KEY AUTOINCREMENT, name TEXT NOT NULL COLLATE NOCASE)'
    );
    exec(
      'CREATE TABLE employees (id INTEGER PRIMARY KEY AUTOINCREMENT, dept_id INTEGER, name TEXT, salary REAL, badge BLOB)'
    );
    exec('CREATE INDEX idx_emp_dept ON employees (dept_id)');
    exec('CREATE VIEW high_earners AS SELECT name, salary FROM employees WHERE salary >= 100');

    exec('INSERT INTO departments (name) VALUES (:name)', { ':name': 'Engineering' });
    exec('INSERT INTO departments (name) VALUES (:name)', { ':name': 'Design' });

    const badgeBytes = new h.binary.ByteArray();
    badgeBytes.writeByte(0xca);
    badgeBytes.writeByte(0xfe);

    exec('INSERT INTO employees (dept_id, name, salary, badge) VALUES (?, ?, ?, ?)', {
      0: 1,
      1: 'Ada',
      2: 150.5,
      3: badgeBytes,
    });
    exec('INSERT INTO employees (dept_id, name, salary) VALUES (:d, :n, :s)', {
      ':d': 1,
      ':n': 'Grace',
      ':s': 130.0,
    });
    exec('INSERT INTO employees (dept_id, name, salary) VALUES (:d, :n, :s)', {
      ':d': 2,
      ':n': 'Dieter',
      ':s': 95.0,
    });

    assert.equal(conn.lastInsertRowID, 3);
    assert.equal(sqlUpdates.filter(u => u[0] === 'insert').length, 5);

    const nocase = exec("SELECT id, name FROM departments WHERE name = 'engineering'");
    assert.equal(nocase.data.length, 1);
    assert.equal(nocase.data[0].name, 'Engineering');

    const grouped = exec(`
      SELECT d.name AS dept, COUNT(e.id) AS headcount, SUM(e.salary) AS total_pay
      FROM departments d
      INNER JOIN employees e ON d.id = e.dept_id
      GROUP BY d.name
      HAVING COUNT(e.id) >= 1
      ORDER BY total_pay DESC
    `);
    assert.equal(grouped.data.length, 2);
    assert.equal(grouped.data[0].dept, 'Engineering');
    assert.equal(grouped.data[0].headcount, 2);
    assert.equal(grouped.data[0].total_pay, 280.5);

    const viewRes = exec('SELECT name, salary FROM high_earners ORDER BY salary DESC');
    assert.deepEqual(
      viewRes.data.map(r => r.name),
      ['Ada', 'Grace']
    );

    const blobRes = exec("SELECT badge FROM employees WHERE name = 'Ada'");
    const readBadge = blobRes.data[0].badge;
    assert.equal(readBadge.readUnsignedByte(), 0xca);
    assert.equal(readBadge.readUnsignedByte(), 0xfe);

    conn.begin();
    assert.equal(conn.inTransaction, true);
    exec("UPDATE employees SET salary = 200 WHERE name = 'Dieter'");
    conn.setSavepoint('sp1');
    exec("DELETE FROM employees WHERE name = 'Grace'");
    assert.equal(exec('SELECT COUNT(*) AS c FROM employees').data[0].c, 2);
    conn.rollbackToSavepoint('sp1');
    assert.equal(exec('SELECT COUNT(*) AS c FROM employees').data[0].c, 3);
    conn.commit();
    assert.equal(conn.inTransaction, false);
    assert.equal(exec("SELECT salary FROM employees WHERE name = 'Dieter'").data[0].salary, 200);

    const pagedStmt = new SQLStatement();
    pagedStmt.sqlConnection = conn;
    pagedStmt.text = 'SELECT name FROM employees ORDER BY id ASC';
    pagedStmt.execute(2);
    assert.equal(pagedStmt.executing, true);
    const page1 = pagedStmt.getResult();
    assert.equal(page1.complete, false);
    assert.deepEqual(
      page1.data.map(r => r.name),
      ['Ada', 'Grace']
    );
    pagedStmt.next(2);
    assert.equal(pagedStmt.executing, false);
    const page2 = pagedStmt.getResult();
    assert.equal(page2.complete, true);
    assert.deepEqual(
      page2.data.map(r => r.name),
      ['Dieter']
    );

    conn.loadSchema(SQLTableSchema, 'employees');
    const schema = conn.getSchemaResult();
    assert.equal(schema.tables.length, 1);
    assert.equal(schema.tables[0].name, 'employees');
    assert.equal(schema.tables[0].columns.length, 5);
    assert.equal(schema.tables[0].columns[0].primaryKey, true);

    conn.attach('aux', null);
    exec('CREATE TABLE aux.tags (label TEXT)');
    exec("INSERT INTO aux.tags (label) VALUES ('featured')");
    assert.equal(exec('SELECT label FROM aux.tags').data[0].label, 'featured');
    conn.detach('aux');

    conn.close();
    assert.equal(conn.connected, false);

    const reader = new SQLConnection();
    reader.open(dbFile, SQLMode.READ);
    const persisted = new SQLStatement();
    persisted.sqlConnection = reader;
    persisted.text = 'SELECT COUNT(*) AS c FROM employees';
    persisted.execute();
    assert.equal(persisted.getResult().data[0].c, 3);

    const illegalWrite = new SQLStatement();
    illegalWrite.sqlConnection = reader;
    illegalWrite.text = "DELETE FROM employees WHERE name = 'Ada'";
    assert.throws(
      () => illegalWrite.execute(),
      err => err instanceof SQLError
    );
    reader.close();

    const asyncConn = new SQLConnection();
    let asyncResult = null;
    asyncConn.openAsync(dbFile, SQLMode.UPDATE, {
      result() {
        const st = new SQLStatement();
        st.sqlConnection = asyncConn;
        st.text = 'SELECT name FROM departments ORDER BY id ASC';
        st.execute(-1, {
          result(res) {
            asyncResult = res.data.map(r => r.name);
          },
          status(err) {
            throw err;
          },
        });
      },
      status(err) {
        throw err;
      },
    });
    h.flushTasks();
    assert.deepEqual(asyncResult, ['Engineering', 'Design']);
    asyncConn.close();
    h.flushTasks();
  } finally {
    h.dispose();
  }
});

test('flash.events, flash.errors & companion AIR classes: event cloning/formatting, DNS records, notifications, permissions, and sensors', async () => {
  await ready;
  const h = createAirHarness();
  try {
    const B = h.B;
    const sampleEvents = [
      new B['flash.events.InvokeEvent']('invoke', false, false, null, ['--open'], 'standard'),
      new B['flash.events.BrowserInvokeEvent'](
        'browserInvoke',
        false,
        false,
        ['a'],
        'app1',
        'pub1',
        'https://example.invalid'
      ),
      new B['flash.events.FileListEvent']('directoryListing', false, false, []),
      new B['flash.events.OutputProgressEvent']('outputProgress', false, false, 10, 50),
      new B['flash.events.NativeWindowBoundsEvent'](
        'move',
        false,
        false,
        new h.geom.Rectangle(0, 0, 10, 10),
        new h.geom.Rectangle(5, 5, 10, 10)
      ),
      new B['flash.events.NativeWindowDisplayStateEvent'](
        'displayStateChange',
        false,
        false,
        'normal',
        'maximized'
      ),
      new B['flash.events.NativeDragEvent']('nativeDragDrop'),
      new B['flash.events.ScreenMouseEvent']('click', false, false, 12, 34),
      new B['flash.events.SQLEvent']('result'),
      new B['flash.events.SQLErrorEvent'](
        'error',
        false,
        false,
        new B['flash.errors.SQLError']('execute', 'syntax error', '', 3115)
      ),
      new B['flash.events.SQLUpdateEvent']('insert', false, false, 'todos', 7),
      new B['flash.events.StorageVolumeChangeEvent']('storageVolumeMount'),
      new B['flash.events.NativeProcessExitEvent']('exit', false, false, 0),
      new B['flash.events.LocationChangeEvent'](
        'locationChange',
        false,
        false,
        'https://example.invalid'
      ),
      new B['flash.events.HTMLUncaughtScriptExceptionEvent'](new Error('boom')),
      new B['flash.events.MediaEvent']('complete'),
      new B['flash.events.DatagramSocketDataEvent'](
        'data',
        false,
        false,
        '127.0.0.1',
        9000,
        '127.0.0.1',
        9001,
        new h.binary.ByteArray()
      ),
      new B['flash.events.ServerSocketConnectEvent']('connect'),
      new B['flash.events.DNSResolverEvent']('lookup', false, false, 'example.com', []),
      new B['flash.events.DRMAuthenticateEvent'](
        'drmAuthenticate',
        false,
        false,
        'hdr',
        'u',
        'p',
        'url',
        'drm'
      ),
      new B['flash.events.DeviceRotationEvent']('update', false, false, 100, 1, 2, 3, [0, 0, 0, 1]),
      new B['flash.events.PermissionEvent']('permissionStatus', false, false, 'granted'),
      new B['flash.events.RemoteNotificationEvent'](
        'notification',
        false,
        false,
        { alert: 'hi' },
        'tok'
      ),
      new B['flash.events.GameInputEvent']('deviceAdded'),
      new B['flash.events.VsyncStateChangeAvailabilityEvent'](
        'VsyncStateChangeAvailability',
        false,
        false,
        true
      ),
    ];

    for (const ev of sampleEvents) {
      const copy = ev.clone();
      assert.notEqual(copy, ev);
      assert.equal(copy.type, ev.type);
      assert.ok(copy.toString().includes(ev.type), copy.toString());
    }

    assert.equal(h.net.ProgressEvent.STANDARD_OUTPUT_DATA, 'standardOutputData');
    assert.equal(h.net.IOErrorEvent.STANDARD_ERROR_IO_ERROR, 'standardErrorIoError');
    assert.equal(h.net.HTTPStatusEvent.HTTP_RESPONSE_STATUS, 'httpResponseStatus');

    const permErr = new B['flash.errors.PermissionError']('denied', 3800);
    assert.equal(permErr.errorID, 3800);
    const drmErr = new B['flash.errors.DRMManagerError']('drm fail', 3300, 12);
    assert.equal(drmErr.subErrorID, 12);

    assert.equal(B['flash.permissions.PermissionStatus'].ONLY_WHEN_IN_USE, 'onlyWhenInUse');
    const srv = new B['flash.net.dns.SRVRecord']();
    srv.target = 'sip.example.com';
    srv.port = 5060;
    assert.equal(srv.port, 5060);
    assert.equal(B['flash.net.dns.DNSResolver'].isSupported, false);
    assert.throws(
      () => new B['flash.net.dns.DNSResolver']().lookup('example.com'),
      err => err.name === 'IllegalOperationError'
    );

    const notifier = new B['flash.notifications.RemoteNotifier']();
    let statusReceived = false;
    notifier.addEventListener('status', ev => {
      statusReceived = ev.level === 'error';
    });
    notifier.subscribe(new B['flash.notifications.RemoteNotifierSubscribeOptions']());
    h.flushTasks();
    assert.equal(statusReceived, true);

    const geo = new B['flash.sensors.Geolocation']();
    assert.equal(B['flash.sensors.Geolocation'].LOCATION_ACCURACY_HUNDRED_METERS, 100);
    let geoPerm = null;
    geo.addEventListener('permissionStatus', ev => {
      geoPerm = ev.status;
    });
    geo.requestPermission();
    h.flushTasks();
    assert.equal(geoPerm, 'denied');

    const preResetFile = B['flash.filesystem.File'].applicationStorageDirectory.resolvePath(
      'ephemeral.txt'
    );
    const fsOut = new B['flash.filesystem.FileStream']();
    fsOut.open(preResetFile, 'write');
    fsOut.writeUTFBytes('temp');
    fsOut.close();
    assert.equal(preResetFile.exists, true);
    h.air.reset();
    assert.equal(preResetFile.exists, false);
  } finally {
    h.dispose();
  }
});

test('flash.data encrypted SQLConnection: open, openAsync, attach, reencrypt, and key validation', async () => {
  await ready;
  const h = createAirHarness({ name: 'Encrypted SQL Verification' });
  try {
    const { B } = h;
    const File = B['flash.filesystem.File'];
    const SQLConnection = B['flash.data.SQLConnection'];
    const SQLStatement = B['flash.data.SQLStatement'];
    const SQLMode = B['flash.data.SQLMode'];
    const ByteArray = h.binary.ByteArray;

    const makeKey = str16 => {
      const ba = new ByteArray();
      ba.writeUTFBytes(str16);
      ba.position = 0;
      return ba;
    };

    const key1 = makeKey('0123456789abcdef');
    const key2 = makeKey('fedcba9876543210');
    const badShortKey = makeKey('short');

    const dbFile = File.applicationStorageDirectory.resolvePath('vault.db');
    const conn = new SQLConnection();

    // Invalid key length must throw #3143
    assert.throws(
      () => conn.open(dbFile, SQLMode.CREATE, false, 1024, badShortKey),
      err => err.errorID === 3143
    );

    conn.open(dbFile, SQLMode.CREATE, false, 1024, key1);
    assert.equal(conn.connected, true);

    const stmt = new SQLStatement();
    stmt.sqlConnection = conn;
    stmt.text = 'CREATE TABLE secrets (id INTEGER PRIMARY KEY, code TEXT)';
    stmt.execute();
    stmt.text = "INSERT INTO secrets (code) VALUES ('alpha-7')";
    stmt.execute();
    conn.close();

    // Opening with wrong key must fail with #3138
    const wrongConn = new SQLConnection();
    assert.throws(
      () => wrongConn.open(dbFile, SQLMode.UPDATE, false, 1024, key2),
      err => err.errorID === 3138
    );

    // Reopen with key1 and reencrypt to key2
    const connRe = new SQLConnection();
    connRe.open(dbFile, SQLMode.UPDATE, false, 1024, key1);

    // reencrypt inside a transaction must fail with #3115
    connRe.begin();
    assert.throws(
      () => connRe.reencrypt(key2),
      err => err.errorID === 3115
    );
    connRe.rollback();

    let reencryptedEvent = false;
    connRe.addEventListener('reencrypt', () => {
      reencryptedEvent = true;
    });
    connRe.reencrypt(key2);
    assert.equal(reencryptedEvent, true);
    connRe.close();

    // Old key1 now fails, new key2 succeeds in openAsync and attach
    assert.throws(
      () => new SQLConnection().open(dbFile, SQLMode.READ, false, 1024, key1),
      err => err.errorID === 3138
    );

    const asyncConn = new SQLConnection();
    let asyncOpened = false;
    asyncConn.addEventListener('open', () => {
      asyncOpened = true;
    });
    asyncConn.openAsync(dbFile, SQLMode.READ, null, false, 1024, key2);
    h.flushTasks();
    assert.equal(asyncOpened, true);
    asyncConn.close();
    h.flushTasks();

    // Attach encrypted database onto main connection
    const mainConn = new SQLConnection();
    mainConn.open(null);
    mainConn.attach('vault', dbFile, null, key2);
    const qStmt = new SQLStatement();
    qStmt.sqlConnection = mainConn;
    qStmt.text = 'SELECT code FROM vault.secrets';
    qStmt.execute();
    const res = qStmt.getResult();
    assert.equal(res.data.length, 1);
    assert.equal(res.data[0].code, 'alpha-7');
    mainConn.close();
  } finally {
    h.dispose();
  }
});

test('flash.html: HTMLLoader, HTMLHost, HTMLWindowCreateOptions, HTMLHistoryItem, and capabilities', async () => {
  await ready;
  const h = createAirHarness({ name: 'HTML Verification' });
  try {
    const { B } = h;
    const HTMLPDFCapability = B['flash.html.HTMLPDFCapability'];
    const HTMLSWFCapability = B['flash.html.HTMLSWFCapability'];
    const HTMLHistoryItem = B['flash.html.HTMLHistoryItem'];
    const HTMLWindowCreateOptions = B['flash.html.HTMLWindowCreateOptions'];
    const HTMLHost = B['flash.html.HTMLHost'];
    const HTMLLoader = B['flash.html.HTMLLoader'];
    const URLRequest = B['flash.net.URLRequest'];

    assert.equal(HTMLPDFCapability.STATUS_OK, 0);
    assert.equal(HTMLPDFCapability.ERROR_INSTALLED_READER_NOT_FOUND, 3201);
    assert.equal(HTMLSWFCapability.STATUS_OK, 0);
    assert.equal(HTMLSWFCapability.ERROR_RUNTIME_NOT_FOUND, 3221);

    const histItem = new HTMLHistoryItem('https://example.com/a', 'https://example.com/a', false, 'Page A');
    assert.equal(histItem.url, 'https://example.com/a');
    assert.equal(histItem.title, 'Page A');

    const opts = new HTMLWindowCreateOptions();
    opts.width = 640;
    opts.height = 480;
    opts.locationBarVisible = true;
    assert.equal(opts.width, 640);
    assert.equal(opts.locationBarVisible, true);

    const loader = new HTMLLoader();
    assert.equal(HTMLLoader.isSupported, true);
    assert.equal(HTMLLoader.pdfCapability, HTMLPDFCapability.ERROR_INSTALLED_READER_NOT_FOUND);
    assert.equal(HTMLLoader.swfCapability, HTMLSWFCapability.STATUS_OK);

    const hostUpdates = [];
    const customHost = new HTMLHost(true);
    customHost.updateTitle = title => hostUpdates.push(`title:${title}`);
    customHost.updateLocation = loc => hostUpdates.push(`loc:${loc}`);
    customHost.updateStatus = status => hostUpdates.push(`status:${status}`);
    loader.htmlHost = customHost;
    assert.equal(customHost.htmlLoader, loader);

    let completed = 0;
    let domInit = 0;
    loader.addEventListener('htmlDOMInitialize', () => domInit++);
    loader.addEventListener('complete', () => completed++);

    loader.loadString('<html><head><title>First Doc</title></head><body>Hello AIR</body></html>');
    assert.equal(domInit, 1);
    assert.equal(completed, 1);
    assert.equal(loader.loaded, true);
    assert.equal(loader.window.document.title, 'First Doc');
    assert.ok(loader.contentHeight >= 400);
    assert.ok(hostUpdates.includes('title:First Doc'));

    loader.load(new URLRequest('https://neoflash.local/second'));
    assert.equal(loader.location, 'https://neoflash.local/second');
    assert.equal(loader.historyLength, 2);
    assert.equal(loader.historyPosition, 1);
    assert.equal(loader.getHistoryAt(0).title, 'First Doc');

    loader.historyBack();
    assert.equal(loader.historyPosition, 0);
    loader.historyForward();
    assert.equal(loader.historyPosition, 1);
    loader.historyGo(-1);
    assert.equal(loader.historyPosition, 0);
    loader.reload();
    loader.cancelLoad();

    let uncaughtMsg = null;
    loader.addEventListener('uncaughtScriptException', ev => {
      uncaughtMsg = ev.exceptionValue?.message;
    });
    loader.window.__throwScriptError(new Error('boom'));
    assert.equal(uncaughtMsg, 'boom');

    customHost.windowFocus();
    customHost.windowBlur();
    loader.window.setStatus('Ready');
    assert.ok(hostUpdates.includes('status:Ready'));

    const popup = HTMLLoader.createRootWindow(true, opts, true, new h.geom.Rectangle(10, 20, 320, 200));
    assert.equal(popup.width, 320);
    assert.equal(popup.height, 200);
  } finally {
    h.dispose();
  }
});

test('flash.media: CameraRoll, CameraUI, MediaPromise, StageWebView, AVURLLoader, Camera, Microphone, and SoundMixer', async () => {
  await ready;
  const h = createAirHarness({ name: 'Media Verification' });
  try {
    const { B } = h;
    const AudioPlaybackMode = B['flash.media.AudioPlaybackMode'];
    const CameraPosition = B['flash.media.CameraPosition'];
    const MediaType = B['flash.media.MediaType'];
    const CameraRoll = B['flash.media.CameraRoll'];
    const CameraRollBrowseOptions = B['flash.media.CameraRollBrowseOptions'];
    const CameraUI = B['flash.media.CameraUI'];
    const StageWebView = B['flash.media.StageWebView'];
    const AVURLLoader = B['flash.media.AVURLLoader'];
    const Camera = B['flash.media.Camera'];
    const Microphone = B['flash.media.Microphone'];
    const SoundMixer = B['flash.media.SoundMixer'];
    const URLRequest = B['flash.net.URLRequest'];

    assert.equal(AudioPlaybackMode.VOICE, 'voice');
    assert.equal(CameraPosition.FRONT, 'front');
    assert.equal(MediaType.IMAGE, 'image');
    assert.equal(MediaType.VIDEO, 'video');

    const roll = new CameraRoll();
    assert.equal(CameraRoll.supportsAddBitmapData, true);
    assert.equal(CameraRoll.supportsBrowseForImage, true);
    assert.equal(CameraRoll.permissionStatus, 'granted');

    const bmd = new h.bitmap.BitmapData(8, 8, true, 0xff336699);
    let rollAdded = false;
    roll.addEventListener('complete', () => {
      rollAdded = true;
    });
    roll.addBitmapData(bmd);
    assert.equal(rollAdded, true);

    const browseOpts = new CameraRollBrowseOptions();
    browseOpts.width = 200;
    browseOpts.height = 150;
    let selectedPromise = null;
    roll.addEventListener('select', ev => {
      selectedPromise = ev.data;
    });
    roll.browseForImage(browseOpts);
    assert.ok(selectedPromise);
    assert.equal(selectedPromise.mediaType, 'image');
    assert.equal(selectedPromise.isAsync, false);
    const input = selectedPromise.open();
    assert.ok(input.bytesAvailable > 0);
    selectedPromise.close();

    const camUI = new CameraUI();
    assert.equal(CameraUI.isSupported, true);
    let camPromise = null;
    camUI.addEventListener('complete', ev => {
      camPromise = ev.data;
    });
    camUI.launch(MediaType.IMAGE);
    assert.ok(camPromise);
    assert.ok(camPromise.file.exists);

    const wv = new StageWebView(true);
    assert.equal(StageWebView.isSupported, true);
    wv.stage = h.stage;
    wv.viewPort = new h.geom.Rectangle(0, 0, 120, 40);
    wv.loadString('<html><head><title>WebView Title</title></head><body>Hello StageWebView</body></html>');
    assert.equal(wv.title, 'WebView Title');
    wv.loadURL('https://example.org/docs');
    assert.equal(wv.isHistoryBackEnabled, true);
    wv.historyBack();
    assert.equal(wv.isHistoryForwardEnabled, true);
    wv.historyForward();
    wv.reload();
    wv.stop();
    wv.assignFocus('top');

    const captureBmd = new h.bitmap.BitmapData(120, 40, true, 0x00000000);
    wv.drawViewPortToBitmapData(captureBmd);
    // Verify non-zero pixels rendered by rasterize_text_rgba
    assert.notEqual(captureBmd.getPixel32(0, 0), 0);
    wv.dispose();

    const avLoader = new AVURLLoader(new URLRequest('app-storage:/CameraRoll/image_1.png'));
    assert.ok(avLoader.bytesLoaded > 0);

    const cam = Camera.getCamera();
    assert.equal(cam.position, 'front');
    const frameBa = new h.binary.ByteArray();
    cam.copyToByteArray(new h.geom.Rectangle(0, 0, 2, 2), frameBa);
    assert.equal(frameBa.length, 16);

    const mic = Microphone.getEnhancedMicrophone();
    assert.equal(Microphone.isSupported, true);
    assert.ok(mic.enhancedOptions);

    SoundMixer.audioPlaybackMode = AudioPlaybackMode.AMBIENT;
    SoundMixer.useSpeakerphoneForVoice = true;
    assert.equal(SoundMixer.audioPlaybackMode, 'ambient');
    assert.equal(SoundMixer.useSpeakerphoneForVoice, true);
  } finally {
    h.dispose();
  }
});

test('flash.net & flash.net.drm: NetworkInfo, DatagramSocket, ServerSocket, Socket, URLRequestDefaults, URLStream, and DRMDeviceGroup', async () => {
  await ready;
  const h = createAirHarness({ name: 'Network Verification' });
  try {
    const { B } = h;
    const IPVersion = B['flash.net.IPVersion'];
    const NetworkInfo = B['flash.net.NetworkInfo'];
    const DatagramSocket = B['flash.net.DatagramSocket'];
    const ServerSocket = B['flash.net.ServerSocket'];
    const Socket = B['flash.net.Socket'];
    const URLRequestDefaults = B['flash.net.URLRequestDefaults'];
    const URLRequest = B['flash.net.URLRequest'];
    const URLRequestMethod = B['flash.net.URLRequestMethod'];
    const URLStream = B['flash.net.URLStream'];
    const DRMDeviceGroup = B['flash.net.drm.DRMDeviceGroup'];

    assert.equal(IPVersion.IPV4, 'IPv4');
    assert.equal(IPVersion.IPV6, 'IPv6');
    assert.equal(NetworkInfo.isSupported, true);
    const interfaces = NetworkInfo.networkInfo.findInterfaces();
    assert.ok(interfaces.length >= 1);
    assert.equal(interfaces[0].name, 'lo0');
    assert.equal(interfaces[0].addresses[0].address, '127.0.0.1');

    // UDP DatagramSocket loopback
    const udp1 = new DatagramSocket();
    const udp2 = new DatagramSocket();
    udp1.bind(41001, '127.0.0.1');
    udp2.bind(41002, '127.0.0.1');
    udp1.receive();
    let receivedUdpText = '';
    udp1.addEventListener('data', ev => {
      receivedUdpText = ev.data.readUTFBytes(ev.data.bytesAvailable);
    });
    const payload = new h.binary.ByteArray();
    payload.writeUTFBytes('ping-udp');
    udp2.send(payload, 0, 0, '127.0.0.1', 41001);
    h.flushTasks();
    assert.equal(receivedUdpText, 'ping-udp');
    udp1.close();
    udp2.close();

    // TCP ServerSocket + Socket loopback
    const srv = new ServerSocket();
    srv.bind(42001, '127.0.0.1');
    srv.listen(5);
    assert.equal(srv.bound, true);
    assert.equal(srv.listening, true);

    let acceptedSocket = null;
    srv.addEventListener('connect', ev => {
      acceptedSocket = ev.socket;
    });

    const client = new Socket();
    client.connect('127.0.0.1', 42001);
    assert.equal(client.connected, true);
    assert.ok(acceptedSocket);
    assert.equal(acceptedSocket.connected, true);

    client.writeUTFBytes('hello-tcp');
    client.flush();
    assert.equal(acceptedSocket.bytesAvailable, 9);
    assert.equal(acceptedSocket.readUTFBytes(9), 'hello-tcp');

    acceptedSocket.writeInt(2026);
    acceptedSocket.flush();
    assert.equal(client.readInt(), 2026);

    client.close();
    acceptedSocket.close();
    srv.close();

    // URLRequestDefaults + URLRequest + URLStream
    const authToken = URLRequestDefaults.setLoginCredentialsForHost('api.neoflash.local', 'alice', 'secret');
    assert.equal(authToken, 'YWxpY2U6c2VjcmV0');
    URLRequestDefaults.userAgent = 'NeoFlashAIR/1.0';
    URLRequestDefaults.idleTimeout = 5000;
    const req = new URLRequest('https://api.neoflash.local/items');
    req.method = URLRequestMethod.PUT;
    assert.equal(req.userAgent, 'NeoFlashAIR/1.0');
    assert.equal(req.idleTimeout, 5000);
    assert.equal(req.method, 'PUT');

    // Write a VFS file and stream it via URLStream
    const f = B['flash.filesystem.File'].applicationStorageDirectory.resolvePath('stream.txt');
    const fs = new B['flash.filesystem.FileStream']();
    fs.open(f, 'write');
    fs.writeUTFBytes('streamed-air-bytes');
    fs.close();

    const stream = new URLStream();
    stream.load(new URLRequest('app-storage:/stream.txt'));
    assert.equal(stream.connected, true);
    assert.equal(stream.readUTFBytes(stream.bytesAvailable), 'streamed-air-bytes');
    stream.close();

    const grp = new DRMDeviceGroup();
    grp.name = 'home-devices';
    assert.equal(grp.name, 'home-devices');
  } finally {
    h.dispose();
  }
});

test('flash.printing & flash.security: PrintJob, PaperSize, XMLSignatureValidator, and IURIDereferencer', async () => {
  await ready;
  const h = createAirHarness({ name: 'Print & Security Verification' });
  try {
    const { B } = h;
    const PaperSize = B['flash.printing.PaperSize'];
    const PrintMethod = B['flash.printing.PrintMethod'];
    const PrintJobOrientation = B['flash.printing.PrintJobOrientation'];
    const PrintUIOptions = B['flash.printing.PrintUIOptions'];
    const PrintJobOptions = B['flash.printing.PrintJobOptions'];
    const PrintJob = B['flash.printing.PrintJob'];
    const ReferencesValidationSetting = B['flash.security.ReferencesValidationSetting'];
    const RevocationCheckSettings = B['flash.security.RevocationCheckSettings'];
    const SignatureStatus = B['flash.security.SignatureStatus'];
    const SignerTrustSettings = B['flash.security.SignerTrustSettings'];
    const XMLSignatureValidator = B['flash.security.XMLSignatureValidator'];

    assert.equal(PaperSize.A4, 'a4');
    assert.equal(PaperSize.ENV_10, 'env_10');
    assert.equal(PrintMethod.VECTOR, 'vector');
    assert.equal(PrintJobOrientation.LANDSCAPE, 'landscape');

    const uiOpts = new PrintUIOptions();
    uiOpts.minPage = 1;
    uiOpts.maxPage = 5;
    const jobOpts = new PrintJobOptions(true);
    jobOpts.printMethod = PrintMethod.BITMAP;

    const pj = new PrintJob();
    assert.equal(PrintJob.isSupported, true);
    assert.ok(pj.papers.length >= 17);
    pj.selectPaperSize(PaperSize.A4);
    assert.equal(pj.paperWidth, 595);
    assert.equal(pj.paperHeight, 842);
    assert.equal(pj.showPageSetupDialog(), true);
    assert.equal(pj.start2(uiOpts, false), true);
    pj.addPage(h.stage, null, jobOpts, 1);
    pj.send();
    assert.equal(PrintJob.active, false);

    // XMLSignatureValidator cryptographic verification
    assert.equal(XMLSignatureValidator.isSupported, true);
    assert.equal(ReferencesValidationSetting.VALID_IDENTITY, 'validIdentity');
    assert.equal(RevocationCheckSettings.BEST_EFFORT, 'bestEffort');
    assert.equal(SignatureStatus.VALID, 'valid');
    assert.equal(SignerTrustSettings.CODE_SIGNING, 'codeSigning');

    const validator = new XMLSignatureValidator();
    const certBytes = new h.binary.ByteArray();
    certBytes.writeUTFBytes('CN=NeoFlash Signer,O=NeoFlash Test Org');
    validator.addCertificate(certBytes, true);

    const derefMap = {
      'urn:doc1': 'Hello World',
    };
    validator.uriDereferencer = {
      dereference(uri) {
        const ba = new h.binary.ByteArray();
        ba.writeUTFBytes(derefMap[uri] ?? '');
        ba.position = 0;
        return ba;
      },
    };

    const sigXml = new h.xml.XML(
      '<Signature xmlns="http://www.w3.org/2000/09/xmldsig#">' +
        '<SignedInfo>' +
        '<CanonicalizationMethod Algorithm="http://www.w3.org/TR/2001/REC-xml-c14n-20010315"/>' +
        '<SignatureMethod Algorithm="http://www.w3.org/2001/04/xmldsig-more#hmac-sha256"/>' +
        '<Reference URI="urn:doc1">' +
        '<DigestMethod Algorithm="http://www.w3.org/2001/04/xmlenc#sha256"/>' +
        '<DigestValue>a591a6d40bf420404a011733cfb7b190d62c65bf0bcda32b57b277d9ad9f146e</DigestValue>' +
        '</Reference>' +
        '</SignedInfo>' +
        '<SignatureValue>WNKhssm76xkUR6XKKe9IE44SGwH3C20SB1LkO054ExA=</SignatureValue>' +
        '</Signature>'
    );

    let verifyComplete = false;
    validator.addEventListener('complete', () => {
      verifyComplete = true;
    });
    validator.verify(sigXml);
    assert.equal(verifyComplete, true);
    assert.equal(validator.digestStatus, SignatureStatus.VALID);
    assert.equal(validator.referencesStatus, SignatureStatus.VALID);
    assert.equal(validator.identityStatus, SignatureStatus.VALID);
    assert.equal(validator.validityStatus, SignatureStatus.VALID);
    assert.equal(validator.signerCN, 'NeoFlash Signer');
    assert.equal(validator.signerDN, 'CN=NeoFlash Signer, O=NeoFlash Test Org');

    // Tamper with <SignedInfo> without re-signing -> digestStatus INVALID
    const tamperedSiXml = new h.xml.XML(
      sigXml.toXMLString().replace('urn:doc1', 'urn:doc2')
    );
    validator.verify(tamperedSiXml);
    assert.equal(validator.digestStatus, SignatureStatus.INVALID);
    assert.equal(validator.validityStatus, SignatureStatus.INVALID);

    // Tamper with dereferenced data -> referencesStatus INVALID
    derefMap['urn:doc1'] = 'Tampered Content';
    validator.verify(sigXml);
    assert.equal(validator.digestStatus, SignatureStatus.VALID);
    assert.equal(validator.referencesStatus, SignatureStatus.INVALID);
    assert.equal(validator.validityStatus, SignatureStatus.INVALID);

    // RSA-SHA256 PKCS#1 v1.5 verification with modular exponentiation (s^e mod n)
    derefMap['urn:doc1'] = 'Hello World';
    const rsaCert = new h.binary.ByteArray();
    rsaCert.writeUTFBytes(
      'CN=RSA Signer,O=NeoFlash Crypto,MOD=01000000000000000000000000000000000000012a00000000000000000000000000000000000007f5,EXP=010001'
    );
    validator.addCertificate(rsaCert, true);
    const rsaSigXml = new h.xml.XML(
      '<Signature xmlns="http://www.w3.org/2000/09/xmldsig#">' +
        '<SignedInfo>' +
        '<CanonicalizationMethod Algorithm="http://www.w3.org/TR/2001/REC-xml-c14n-20010315"/>' +
        '<SignatureMethod Algorithm="http://www.w3.org/2001/04/xmldsig-more#rsa-sha256"/>' +
        '<Reference URI="urn:doc1">' +
        '<DigestMethod Algorithm="http://www.w3.org/2001/04/xmlenc#sha256"/>' +
        '<DigestValue>a591a6d40bf420404a011733cfb7b190d62c65bf0bcda32b57b277d9ad9f146e</DigestValue>' +
        '</Reference>' +
        '</SignedInfo>' +
        '<SignatureValue>AMTPYoaq2xc5OhIQoTUglHZwGsNZi7LriP9JCrCHjCN+K9vAjFN3LTY=</SignatureValue>' +
        '</Signature>'
    );
    validator.verify(rsaSigXml);
    assert.equal(validator.digestStatus, SignatureStatus.VALID);
    assert.equal(validator.referencesStatus, SignatureStatus.VALID);
    assert.equal(validator.identityStatus, SignatureStatus.VALID);
    assert.equal(validator.validityStatus, SignatureStatus.VALID);
    assert.equal(validator.signerCN, 'RSA Signer');
  } finally {
    h.dispose();
  }
});

test('flash.text, flash.ui, flash.external, flash.display3D, flash.system & desktop drag/menu/clipboard lifecycle', async () => {
  await ready;
  const h = createAirHarness({ name: 'UI, StageText, 3D & System Verification' });
  try {
    const { B } = h;
    const StageTextInitOptions = B['flash.text.StageTextInitOptions'];
    const StageText = B['flash.text.StageText'];
    const NativeApplication = B['flash.desktop.NativeApplication'];
    const NativeDragManager = B['flash.desktop.NativeDragManager'];
    const Clipboard = B['flash.desktop.Clipboard'];
    const ContextMenu = B['flash.ui.ContextMenu'];
    const ContextMenuItem = B['flash.ui.ContextMenuItem'];
    const GameInput = B['flash.ui.GameInput'];
    const Multitouch = B['flash.ui.Multitouch'];
    const ExtensionContext = B['flash.external.ExtensionContext'];
    const Context3D = B['flash.display3D.Context3D'];
    const Capabilities = B['flash.system.Capabilities'];
    const Security = B['flash.system.Security'];
    const LoaderContext = B['flash.system.LoaderContext'];

    // StageText + NativeApplication clipboard commands
    const stOpts = new StageTextInitOptions(true);
    const st = new StageText(stOpts);
    st.stage = h.stage;
    st.viewPort = new h.geom.Rectangle(0, 0, 200, 40);
    st.restrict = 'A-Z0-9 ';
    st.maxChars = 10;
    st.text = 'Abc123!@#456789';
    assert.equal(st.text, 'A123456789');
    st.assignFocus();
    st.selectRange(0, 4);
    assert.equal(NativeApplication.nativeApplication.copy(), true);
    assert.equal(Clipboard.generalClipboard.getData('air:text'), 'A123');
    assert.equal(NativeApplication.nativeApplication.cut(), true);
    assert.equal(st.text, '456789');
    assert.equal(NativeApplication.nativeApplication.paste(), true);
    assert.equal(st.text, 'A123456789');
    assert.equal(NativeApplication.nativeApplication.selectAll(), true);
    assert.equal(NativeApplication.nativeApplication.clear(), true);
    assert.equal(st.text, '');

    st.text = 'RENDER';
    st.selectRange(0, 3);
    assert.equal(st._domElement.value, 'RENDER');
    assert.equal(st._domElement.selectionStart, 0);
    assert.equal(st._domElement.selectionEnd, 3);
    assert.equal(st._domElement.style.width, '200px');
    const stBmd = new h.bitmap.BitmapData(200, 40, true, 0);
    st.drawViewPortToBitmapData(stBmd);
    assert.notEqual(stBmd.getPixel32(0, 0), 0);
    let deactivated = false;
    st.addEventListener('softKeyboardDeactivate', () => {
      deactivated = true;
    });
    st._blurFocus();
    assert.equal(deactivated, true);
    st.dispose();

    // Clipboard FILE_PROMISE_LIST_FORMAT materializes promised files into FILE_LIST_FORMAT
    const promiseCb = new Clipboard();
    const promisedInput = new h.binary.ByteArray();
    promisedInput.writeUTFBytes('promised-payload');
    promisedInput.position = 0;
    const filePromise = {
      relativePath: 'exports/report.txt',
      isAsync: false,
      open() {
        promisedInput.position = 0;
        return promisedInput;
      },
      close() {},
      reportError() {},
    };
    assert.equal(promiseCb.setData('air:file promise list', [filePromise]), true);
    assert.equal(promiseCb.hasFormat('air:file list'), true);
    const materializedFiles = promiseCb.getData('air:file list');
    assert.equal(materializedFiles.length, 1);
    assert.equal(materializedFiles[0].exists, true);
    assert.equal(materializedFiles[0].name, 'report.txt');

    // DeviceRotation quaternion calculation via Rust AirKernel & Geolocation position updates
    const rot = new B['flash.sensors.DeviceRotation']();
    let rotEvent = null;
    rot.addEventListener('update', ev => {
      rotEvent = ev;
    });
    rot._dispatchOrientation(90, 30, -15, 123456);
    assert.ok(rotEvent);
    assert.equal(rotEvent.yaw, 90);
    assert.equal(rotEvent.pitch, 30);
    assert.equal(rotEvent.roll, -15);
    assert.equal(rotEvent.quaternion.length, 4);
    const qNorm =
      rotEvent.quaternion[0] ** 2 +
      rotEvent.quaternion[1] ** 2 +
      rotEvent.quaternion[2] ** 2 +
      rotEvent.quaternion[3] ** 2;
    assert.ok(Math.abs(qNorm - 1) < 1e-6);

    const geo = new B['flash.sensors.Geolocation']();
    let geoEvent = null;
    geo.addEventListener('update', ev => {
      geoEvent = ev;
    });
    geo._dispatchPosition({ latitude: 37.7749, longitude: -122.4194, accuracy: 5 }, 123457);
    assert.ok(geoEvent);
    assert.equal(geoEvent.latitude, 37.7749);
    assert.equal(geoEvent.longitude, -122.4194);

    // NativeDragManager 7-event lifecycle
    const dragEvents = [];
    for (const type of [
      'nativeDragStart',
      'nativeDragEnter',
      'nativeDragOver',
      'nativeDragExit',
      'nativeDragDrop',
      'nativeDragUpdate',
      'nativeDragComplete',
    ]) {
      h.stage.addEventListener(type, ev => dragEvents.push(ev.type));
    }
    const dragCb = new Clipboard();
    dragCb.setData('air:text', 'drag-payload');
    NativeDragManager.acceptDragDrop(h.stage);
    NativeDragManager.doDrag(h.stage, dragCb);
    h.flushTasks();
    const cancelOpts = new B['flash.desktop.NativeDragOptions']();
    cancelOpts.allowCopy = false;
    cancelOpts.allowMove = false;
    cancelOpts.allowLink = false;
    NativeDragManager.acceptDragDrop(h.stage);
    NativeDragManager.doDrag(h.stage, dragCb, null, null, cancelOpts);
    h.flushTasks();
    assert.deepEqual(dragEvents, [
      'nativeDragStart',
      'nativeDragEnter',
      'nativeDragOver',
      'nativeDragUpdate',
      'nativeDragDrop',
      'nativeDragComplete',
      'nativeDragStart',
      'nativeDragEnter',
      'nativeDragOver',
      'nativeDragUpdate',
      'nativeDragExit',
      'nativeDragComplete',
    ]);

    // ContextMenu & ContextMenuItem
    const cm = new ContextMenu();
    const item = new ContextMenuItem('Inspect', true, true, true);
    const clonedItem = item.clone();
    assert.equal(clonedItem.caption, 'Inspect');
    cm.customItems = [item];
    cm.hideBuiltInItems();
    assert.equal(cm.builtInItems.save, false);
    const menuEvents = [];
    cm.addEventListener('preparing', () => menuEvents.push('preparing'));
    cm.addEventListener('displaying', () => menuEvents.push('displaying'));
    cm.display(h.stage, 10, 20);
    assert.deepEqual(menuEvents, ['preparing', 'displaying']);

    // GameInput & Multitouch
    assert.equal(GameInput.isSupported, true);
    assert.equal(GameInput.numDevices, 1);
    const dev = GameInput.getDeviceAt(0);
    dev.enabled = true;
    dev.startCachingSamples(10, ['AXIS_0', 'BUTTON_0']);
    const sampleBa = new h.binary.ByteArray();
    assert.equal(dev.getCachedSamples(sampleBa, false), 2);
    assert.ok(sampleBa.length > 0);
    assert.equal(Multitouch.supportsGestureEvents, true);

    // ExtensionContext
    const ext = ExtensionContext.createExtensionContext('com.neoflash.test', 'core');
    assert.equal(ext.call('ping', 42), 42);
    assert.ok(ExtensionContext.getExtensionDirectory('com.neoflash.test').nativePath.includes('com.neoflash.test'));
    ext.dispose();

    // Context3D & Textures
    const ctx3d = new Context3D();
    const tex = ctx3d.createTexture(64, 64, 'bgra', false);
    const rectTex = ctx3d.createRectangleTexture(128, 64, 'bgra', false);
    const bmd3d = new h.bitmap.BitmapData(4, 4, true, 0xffffffff);
    tex.uploadFromBitmapData(bmd3d);
    rectTex.uploadFromBitmapData(bmd3d);
    const ib = ctx3d.createIndexBuffer(6, 'staticDraw');
    const vb = ctx3d.createVertexBuffer(4, 3, 'dynamicDraw');
    ib.dispose();
    vb.dispose();
    tex.dispose();
    rectTex.dispose();

    // Capabilities & Security & LoaderContext
    assert.ok(Array.isArray(Capabilities.languages) && Capabilities.languages.length >= 1);
    assert.equal(Security.APPLICATION, 'application');
    const lc = new LoaderContext();
    assert.equal(lc.imageDecodingPolicy, 'onDemand');

    // Stage.vsyncEnabled & VsyncStateChangeAvailabilityEvent
    let vsyncEv = null;
    h.stage.addEventListener(
      B['flash.events.VsyncStateChangeAvailabilityEvent'].VSYNC_STATE_CHANGE_AVAILABILITY,
      ev => {
        vsyncEv = ev;
      }
    );
    h.stage.vsyncEnabled = false;
    assert.equal(h.stage.vsyncEnabled, false);
    assert.ok(vsyncEv);

    // TouchEvent & TransformGestureEvent AIR extensions + DRM/AV/StageVideo events
    const TouchEvent = h.eventFamilies.TouchEvent;
    const TransformGestureEvent = h.eventFamilies.TransformGestureEvent;
    assert.equal(TouchEvent.PROXIMITY_BEGIN, 'proximityBegin');
    const tev = new TouchEvent(TouchEvent.PROXIMITY_MOVE);
    const tbuf = new h.binary.ByteArray();
    assert.equal(tev.getSamples(tbuf, true), 1);
    assert.equal(tbuf.length, 12);
    assert.equal(tev.isToolButtonDown(0), false);
    assert.equal(tev.touchIntent, 'unknown');
    assert.equal(TransformGestureEvent.GESTURE_DIRECTIONAL_TAP, 'gestureDirectionalTap');
    const gev = new TransformGestureEvent(TransformGestureEvent.GESTURE_DIRECTIONAL_TAP);
    assert.equal(gev.velocity, 0);

    const avEv = new B['flash.events.AVHTTPStatusEvent']('avHttpResponseStatus', false, false, 200, 'https://a.test', []);
    assert.equal(avEv.clone().status, 200);
    const dgEv = new B['flash.events.DRMDeviceGroupEvent']('addToDeviceGroupComplete');
    assert.equal(dgEv.clone().type, 'addToDeviceGroupComplete');
    const dgeEv = new B['flash.events.DRMDeviceGroupErrorEvent']('addToDeviceGroupError', false, false, 'err', 100, 5);
    assert.equal(dgeEv.clone().subErrorID, 5);
    const dsEv = new B['flash.events.DRMStatusEvent']('drmStatus');
    assert.equal(dsEv.clone().type, 'drmStatus');
    const svEv = new B['flash.events.StageVideoEvent']('renderState', false, false, 'accelerated', 'BT.709');
    assert.equal(svEv.clone().colorSpace, 'BT.709');

    // File.uploadUnencoded & FileReference.uploadUnencoded & Responder
    const uploadFile = B['flash.filesystem.File'].applicationStorageDirectory.resolvePath('up.txt');
    const ufs = new B['flash.filesystem.FileStream']();
    ufs.open(uploadFile, 'write');
    ufs.writeUTFBytes('hello-upload');
    ufs.close();
    let fileUploaded = false;
    uploadFile.addEventListener('complete', () => {
      fileUploaded = true;
    });
    uploadFile.uploadUnencoded(new B['flash.net.URLRequest']('https://upload.neoflash.local/put'));
    h.flushTasks();
    assert.equal(fileUploaded, true);

    const fref = new B['flash.net.FileReference']();
    let frefUploaded = false;
    fref.addEventListener('complete', () => {
      frefUploaded = true;
    });
    fref.uploadUnencoded(new B['flash.net.URLRequest']('https://upload.neoflash.local/put'));
    h.flushTasks();
    assert.equal(frefUploaded, true);

    let openRespValue = null;
    let stmtRespRows = null;
    let errRespCode = null;
    const respConn = new B['flash.data.SQLConnection']();
    respConn.openAsync(
      null,
      B['flash.data.SQLMode'].CREATE,
      new B['flash.net.Responder'](res => {
        openRespValue = res;
      })
    );
    h.flushTasks();
    assert.equal(openRespValue?.type, 'open');

    const respStmt = new B['flash.data.SQLStatement']();
    respStmt.sqlConnection = respConn;
    respStmt.text = 'SELECT 42 AS answer';
    respStmt.execute(
      -1,
      new B['flash.net.Responder'](res => {
        stmtRespRows = res.data;
      })
    );
    h.flushTasks();
    assert.deepEqual(stmtRespRows, [{ answer: 42 }]);

    const badStmt = new B['flash.data.SQLStatement']();
    badStmt.sqlConnection = respConn;
    badStmt.text = 'SELECT * FROM missing_responder_table';
    badStmt.execute(
      -1,
      new B['flash.net.Responder'](
        () => {},
        err => {
          errRespCode = err.errorID;
        }
      )
    );
    h.flushTasks();
    assert.equal(typeof errRespCode, 'number');
    respConn.close();
  } finally {
    h.dispose();
  }
});

