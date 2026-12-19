const assert = require('node:assert/strict');
const { test } = require('node:test');
const { PlaybackQueue } = require('../../web/player/queue.js');
const { AmPlayer } = require('../../web/player/player.js');

const mk = (id, name = `Song ${id}`) => ({ track: String(id), name, artist: `Artist ${id}`, duration: 180000 });
const ids = (q) => q.entries.map((e) => e.track);
const ordIds = (q) => (q.ordered ? q.ordered.map((e) => e.track) : null);

test('prepend (Play Next) inserts LIFO at pos + 1 while preserving internal order for multi-track additions', () => {
  const q = new PlaybackQueue([mk(1), mk(2), mk(3)], { pos: 0 });
  const a = q.prepend([mk(10)]);
  assert.deepEqual(ids(q), ['1', '10', '2', '3']);
  assert.equal(a.length, 1);

  // Repeated Play Next inserts immediately after current (LIFO)
  q.prepend([mk(11), mk(12)]);
  assert.deepEqual(ids(q), ['1', '11', '12', '10', '2', '3']);

  // Duplicate song gets a distinct _qid so references never collide
  const [dup] = q.prepend([mk(10)]);
  assert.notEqual(dup._qid, a[0]._qid);
  assert.deepEqual(ids(q), ['1', '10', '11', '12', '10', '2', '3']);

  // clear: true matches MusicKit prependToQueue({ clear: true })
  q.prepend([mk(99)], { clear: true });
  assert.deepEqual(ids(q), ['1', '99']);
  assert.equal(q.more, null);
});

test('append (Play Last) inserts FIFO at appendTargetIndex before isAuto continuation tracks', () => {
  const q = new PlaybackQueue([mk(1), mk(2)], { pos: 0 });
  q.append([mk(10)]);
  q.append([mk(11), mk(12)]);
  assert.deepEqual(ids(q), ['1', '2', '10', '11', '12']);

  // Auto-fetched station tracks are marked isAuto: true
  q.appendAuto([mk(100), mk(101)]);
  assert.equal(q.appendTargetIndex, 5);
  assert.deepEqual(ids(q), ['1', '2', '10', '11', '12', '100', '101']);

  // Play Last inserts before auto continuation tracks (exact MusicKit gc.appendTargetIndex)
  q.append([mk(20)]);
  assert.deepEqual(ids(q), ['1', '2', '10', '11', '12', '20', '100', '101']);
  assert.equal(q.appendTargetIndex, 6);
});

test('prepend / append on uninitiated queue (pos = -1) insert safely', () => {
  const q = new PlaybackQueue([], { pos: -1 });
  q.prepend([mk(1), mk(2)]);
  assert.deepEqual(ids(q), ['1', '2']);
  q.clearAfterCurrent();
  assert.deepEqual(ids(q), []);
});

test('insertAt clamps to pos + 1 .. length', () => {
  const q = new PlaybackQueue([mk(1), mk(2), mk(3)], { pos: 1 });
  q.insertAt(0, [mk(10)]);
  assert.deepEqual(ids(q), ['1', '2', '10', '3']);
  q.insertAt(99, [mk(20)]);
  assert.deepEqual(ids(q), ['1', '2', '10', '3', '20']);
});

test('removeAt guards current track, adjusts pos when removing history, and syncs ordered', () => {
  const q = new PlaybackQueue([mk(1), mk(2), mk(3), mk(4)], { pos: 2 });
  assert.equal(q.removeAt(2), null);
  assert.equal(q.removeAt(-1), null);
  assert.equal(q.removeAt(99), null);

  const removedHistory = q.removeAt(0);
  assert.equal(removedHistory.track, '1');
  assert.equal(q.pos, 1);
  assert.deepEqual(ids(q), ['2', '3', '4']);

  const removedNext = q.removeAt(2);
  assert.equal(removedNext.track, '4');
  assert.equal(q.pos, 1);
  assert.deepEqual(ids(q), ['2', '3']);
});

test('move reorders upcoming entries only without mutating ordered', () => {
  const q = new PlaybackQueue([mk(1), mk(2), mk(3), mk(4)], { pos: 0, shuffle: true });
  const savedOrdered = ordIds(q);
  assert.equal(q.move(0, 2), false);
  assert.equal(q.move(2, 0), false);
  assert.equal(q.move(1, 1), false);
  assert.equal(q.move(1, 3), true);
  assert.deepEqual(ordIds(q), savedOrdered);
});

test('shuffle keeps current track, preserves Play Next / Play Last in ordered, and restores cleanly', () => {
  const q = new PlaybackQueue([mk(1), mk(2), mk(3), mk(4)], { pos: 0 });
  q.appendAuto([mk(90), mk(91)]);
  let seed = 0.25;
  const rng = () => { seed = (seed * 7 + 0.13) % 1; return seed; };

  q.setShuffle(true, rng);
  assert.equal(q.pos, 0);
  assert.equal(q.entries[0].track, '1');
  // Auto tracks stay at the end even when shuffled
  assert.deepEqual(q.entries.slice(-2).map((e) => e.track), ['90', '91']);
  assert.deepEqual(ordIds(q), ['1', '2', '3', '4', '90', '91']);

  // Play Next inserts right after current in both entries and ordered
  q.prepend([mk(10)]);
  assert.equal(q.entries[1].track, '10');
  assert.deepEqual(ordIds(q), ['1', '10', '2', '3', '4', '90', '91']);

  // Play Last inserts before auto tracks in both entries and ordered
  q.append([mk(20)]);
  assert.equal(q.entries[q.entries.length - 3].track, '20');
  assert.deepEqual(ordIds(q), ['1', '10', '2', '3', '4', '20', '90', '91']);

  // Remove one shuffled upcoming song (track '3')
  const idx3 = q.entries.findIndex((e) => e.track === '3');
  q.removeAt(idx3);

  // Advance to Play Next track '10' then unshuffle
  q.pos = 1;
  assert.equal(q.currentItem.track, '10');
  q.setShuffle(false);
  assert.equal(q.ordered, null);
  assert.deepEqual(ids(q), ['1', '10', '2', '4', '20', '90', '91']);
  assert.equal(q.pos, 1);
});

test('history returns played tracks most-recent-first and upcoming returns remaining tracks', () => {
  const q = new PlaybackQueue([mk(1), mk(2), mk(3), mk(4)], { pos: 2 });
  assert.deepEqual(q.history().map((x) => [x.entry.track, x.index]), [['2', 1], ['1', 0]]);
  assert.deepEqual(q.upcoming().map((x) => [x.entry.track, x.index]), [['4', 3]]);
  assert.equal(q.upcomingEntry('off').track, '4');
  assert.equal(q.upcomingEntry('one'), null);

  q.pos = 3;
  assert.equal(q.upcomingEntry('off'), null);
  assert.equal(q.upcomingEntry('all').track, '1');
});

test('AmPlayer playNext and playLater handle active queue, single-song, and idle states', () => {
  function makeStub(overrides = {}) {
    const calls = { playAt: [], prepareNext: 0 };
    const stub = Object.assign(Object.create(AmPlayer.prototype), {
      queue: null,
      current: null,
      shuffle: false,
      repeat: 'off',
      queueAddedIds: new Set(),
      queueAddedTimers: new Map(),
      duration: () => 200,
      playAt: (pos) => { calls.playAt.push(pos); return Promise.resolve(); },
      prepareNext: () => { calls.prepareNext++; },
      renderModes: () => {},
      renderQueue: () => {},
      pulseQueueButton: () => {},
      ...overrides,
    });
    return { stub, calls };
  }

  // 1) Idle state with shuffle ON: preserves explicit order, does not overwrite user shuffle setting
  {
    const { stub, calls } = makeStub({ shuffle: true });
    stub.playNext([mk(1), mk(2)]);
    assert.equal(stub.shuffle, true);
    assert.deepEqual(ids(stub.queue), ['1', '2']);
    assert.deepEqual(calls.playAt, [0]);
  }
  {
    const { stub, calls } = makeStub({ shuffle: true });
    stub.playLater([mk(5), mk(6)]);
    assert.equal(stub.shuffle, true);
    assert.deepEqual(ids(stub.queue), ['5', '6']);
    assert.deepEqual(calls.playAt, [0]);
  }

  // 2) Single-song state (queue === null, current !== null): creates queue with current at pos 0
  {
    const { stub, calls } = makeStub({
      current: { track: '9', country: 'us', title: 'Now', artist: 'A', artists: [], album: 'Alb', href: '', albumHref: '', artwork: '' },
    });
    stub.playNext(mk(10));
    assert.ok(stub.queue instanceof PlaybackQueue);
    assert.deepEqual(ids(stub.queue), ['9', '10']);
    assert.equal(stub.queue.pos, 0);
    assert.equal(calls.prepareNext, 1);

    stub.playLater(mk(11));
    assert.deepEqual(ids(stub.queue), ['9', '10', '11']);
    assert.equal(calls.prepareNext, 2);
  }

  // 3) Active queue state: LIFO playNext, FIFO playLater
  {
    const { stub, calls } = makeStub({
      current: { track: '1', title: 'Song 1' },
      queue: new PlaybackQueue([mk(1), mk(2), mk(3)], { pos: 0 }),
    });
    stub.playNext(mk(50));
    stub.playNext(mk(51));
    stub.playLater(mk(60));
    assert.deepEqual(ids(stub.queue), ['1', '51', '50', '2', '3', '60']);
    assert.equal(calls.prepareNext, 3);
  }
});
