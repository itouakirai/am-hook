// Offline unit tests for web/mv/webvtt.mjs, web/mv/radio.mjs, web/station.mjs (kind/license), and web/views/links.mjs.
// Run with: node --test tests/unit/radio_webvtt.mjs
import assert from 'node:assert/strict';
import fs from 'node:fs';
import path from 'node:path';
import { test } from 'node:test';
import { pathToFileURL } from 'node:url';

const hlsUrl = pathToFileURL(path.resolve('web/mv/hls.mjs')).href;
const captionsUrl = pathToFileURL(path.resolve('web/mv/captions.mjs')).href;
const webvttUrl = pathToFileURL(path.resolve('web/mv/webvtt.mjs')).href;
const linksUrl = pathToFileURL(path.resolve('web/views/links.mjs')).href;

const stubEngineUrl = 'data:text/javascript;base64,' + Buffer.from(
  'export class Core { close() {} } export async function downloadStreams() { throw new Error("stub"); }',
).toString('base64');
const stubStationUrl = 'data:text/javascript;base64,' + Buffer.from(
  'export async function requestLicense() { throw new Error("stub"); }',
).toString('base64');

const radioSource = fs.readFileSync('web/mv/radio.mjs', 'utf8')
  .replace("'/assets/mv/hls.mjs'", JSON.stringify(hlsUrl))
  .replace("'/assets/mv/engine.mjs'", JSON.stringify(stubEngineUrl))
  .replace("'/assets/mv/captions.mjs'", JSON.stringify(captionsUrl))
  .replace("'/assets/mv/webvtt.mjs'", JSON.stringify(webvttUrl))
  .replace("'/assets/station.mjs'", JSON.stringify(stubStationUrl));
const radioUrl = 'data:text/javascript;base64,' + Buffer.from(radioSource).toString('base64');

const webvtt = await import(webvttUrl);
const radio = await import(radioUrl);
const { parseAppleLink } = await import(linksUrl);

const u32 = (n) => { const b = Buffer.alloc(4); b.writeUInt32BE(n >>> 0); return b; };
const u64 = (n) => { const b = Buffer.alloc(8); b.writeBigUInt64BE(BigInt(n)); return b; };
const box = (type, ...parts) => { const data = Buffer.concat(parts); return Buffer.concat([u32(data.length + 8), Buffer.from(type), data]); };
const full = (type, ver, flags, ...parts) => box(type, Buffer.from([ver, (flags >> 16) & 0xff, (flags >> 8) & 0xff, flags & 0xff]), ...parts);

function makeInit(timescale, v1 = false) {
  const mdhd = v1
    ? full('mdhd', 1, 0, u64(0), u64(0), u32(timescale), u64(0), Buffer.alloc(4))
    : full('mdhd', 0, 0, u32(0), u32(0), u32(timescale), u32(0), Buffer.alloc(4));
  return new Uint8Array(box('moov', box('trak', box('mdia', mdhd))));
}

function makeSegWithTfdt(bdt, v1 = true) {
  const tfdt = v1 ? full('tfdt', 1, 0, u64(bdt)) : full('tfdt', 0, 0, u32(Number(bdt)));
  return new Uint8Array(Buffer.concat([box('moof', box('traf', tfdt)), box('mdat', Buffer.from([1, 2, 3, 4]))]));
}

test('MP4 timing helpers keep full 64-bit tfdt precision', () => {
  assert.equal(webvtt.initTimescale(makeInit(30000, false)), 30000n);
  assert.equal(webvtt.initTimescale(makeInit(48000, true)), 48000n);
  assert.equal(webvtt.firstTfdt(makeSegWithTfdt(4623868080506n, true)), 4623868080506n);
  assert.equal(webvtt.firstTfdt(makeSegWithTfdt(300000, false)), 300000n);
  // 截断头部字节仍能解析 tfdt
  const head = makeSegWithTfdt(4623868080506n, true).subarray(0, 36);
  assert.equal(webvtt.firstTfdt(head), 4623868080506n);
  assert.equal(webvtt.mediaBasePts90k(4623868080506n, 30000n), (4623868080506n * 3n) % (1n << 33n));
  assert.equal(webvtt.mediaBasePts90k(null, 30000n), null);
  assert.equal(webvtt.mediaBasePts90k(100n, 0n), null);
});

test('parseSubtitlePlaylist parses plain, byte-range and encrypted playlists', () => {
  const base = 'https://cdn.example/vtt/index.m3u8';
  const plain = webvtt.parseSubtitlePlaylist(`#EXTM3U
#EXT-X-TARGETDURATION:6
#EXT-X-MEDIA-SEQUENCE:10
#EXTINF:6,
seg_10.vtt
#EXTINF:4.5,
seg_11.vtt
#EXT-X-ENDLIST`, base);
  assert.equal(plain.ended, true);
  assert.equal(plain.encrypted, false);
  assert.equal(plain.segments.length, 2);
  assert.equal(plain.segments[0].seq, 10);
  assert.equal(plain.segments[0].start, 0);
  assert.equal(plain.segments[1].start, 6);
  assert.equal(plain.duration, 10.5);
  assert.equal(plain.segments[1].url, 'https://cdn.example/vtt/seg_11.vtt');

  const ranged = webvtt.parseSubtitlePlaylist(`#EXTM3U
#EXTINF:6,
#EXT-X-BYTERANGE:10@20
sub.vtt
#EXTINF:6,
#EXT-X-BYTERANGE:15
sub.vtt
#EXT-X-ENDLIST`, base);
  assert.deepEqual(ranged.segments[1].range, { offset: 30, length: 15 });

  const enc = webvtt.parseSubtitlePlaylist(`#EXTM3U
#EXT-X-KEY:METHOD=SAMPLE-AES,URI="skd://linear/key"
#EXTINF:6,
seg.vtt
#EXT-X-ENDLIST`, base);
  assert.equal(enc.encrypted, true);
  assert.equal(enc.segments[0].encrypted, true);
});

test('mergeWebVttSegments matches Hiro PR #3 rebasing, deduplication, and formatting', () => {
  const mod = 1n << 33n;
  const cases = [
    [
      'trimmed_live_vod_64bit_tfdt',
      'WEBVTT\nX-TIMESTAMP-MAP=LOCAL:00:00:00.000,MPEGTS:453298512\n\n21:35:52.599 --> 21:35:56.737\n>> This feeling.\n',
      webvtt.mediaBasePts90k(4623868080506n, 30000n),
      null,
      '00:00:13.582 --> 00:00:17.720\n>> This feeling.',
    ],
    [
      'standard_vod_zero_shift',
      'WEBVTT\nX-TIMESTAMP-MAP=LOCAL:00:00:00.000,MPEGTS:900000\n\n00:00:05.000 --> 00:00:08.500\nhello\n',
      webvtt.mediaBasePts90k(300000n, 30000n),
      null,
      '00:00:05.000 --> 00:00:08.500\nhello',
    ],
    [
      'reversed_attrs_nonzero_local_and_mmss',
      'WEBVTT\nX-TIMESTAMP-MAP=MPEGTS:900000,LOCAL:01:00.000\n\n01:02.500 --> 01:04.000\nshort\n',
      900000n,
      null,
      '00:00:02.500 --> 00:00:04.000\nshort',
    ],
    [
      'mpegts_33bit_wraparound',
      `WEBVTT\nX-TIMESTAMP-MAP=LOCAL:00:00:00.000,MPEGTS:${mod - 900000n}\n\n00:00:25.000 --> 00:00:28.000\nwrapped\n`,
      mod - 900000n,
      null,
      '00:00:25.000 --> 00:00:28.000\nwrapped',
    ],
    [
      'pre_start_cue_clamped_and_max_duration_clipped',
      'WEBVTT\nX-TIMESTAMP-MAP=LOCAL:00:00:00.000,MPEGTS:0\n\n'
      + '00:00:01.000 --> 00:00:04.000\nbefore\n\n'
      + '00:00:08.000 --> 00:00:12.000\nspans-zero\n\n'
      + '00:00:28.000 --> 00:00:34.000\nclipped-end\n\n'
      + '00:00:40.000 --> 00:00:42.000\npast-cap\n',
      900000n,
      20.0,
      '00:00:00.000 --> 00:00:02.000\nspans-zero\n\n00:00:18.000 --> 00:00:20.000\nclipped-end',
    ],
  ];
  for (const [label, seg, basePts, maxDur, expected] of cases) {
    assert.equal(webvtt.mergeWebVttSegments([seg], { mediaBasePts90k: basePts, maxDuration: maxDur }), `WEBVTT\n\n${expected}\n`, label);
  }
  assert.equal(webvtt.mergeWebVttSegments([]), 'WEBVTT\n\n');

  const seg1 = '\ufeffWEBVTT\nX-TIMESTAMP-MAP=LOCAL:00:00:00.000,MPEGTS:453298512\n\n'
    + 'NOTE ignored comment\n\n'
    + 'STYLE\n::cue { color: white; }\n\n'
    + '21:36:49.890 --> 21:36:55.896\n[cheering]\n\n';
  const seg2 = 'WEBVTT\nX-TIMESTAMP-MAP=LOCAL:00:00:00.000,MPEGTS:453298512\n\n'
    + 'STYLE\n::cue { color: white; }\n\n'
    + '21:36:49.890 --> 21:36:55.896\n[cheering]\n\n'
    + '21:36:49.690 --> 21:36:59.533 align:middle line:-3\n\n♪\n♪ ♪\n\n'
    + '21:36:59.933 --> 21:37:05.939\n♪ [instrumental]\n\n';
  const merged = webvtt.mergeWebVttSegments([seg1, seg2], { mediaBasePts90k: webvtt.mediaBasePts90k(4623868080506n, 30000n) });
  assert.equal((merged.match(/STYLE/g) || []).length, 1);
  assert.equal((merged.match(/\[cheering\]/g) || []).length, 1);
  assert.equal(merged.includes('ignored comment'), false);
  assert.equal((merged.match(/-->/g) || []).length, 3);
  assert.ok(merged.includes('00:01:10.673 --> 00:01:20.516 align:middle line:-3\n♪\n♪ ♪'));
  assert.ok(merged.indexOf('00:01:10.673') < merged.indexOf('00:01:10.873'));
});

test('WebVttPlayer lazily loads only active track and cleans up on destroy', async () => {
  const realFetch = globalThis.fetch;
  const realDoc = globalThis.document;
  const realCue = globalThis.VTTCue;
  const fetchedUrls = [];
  const nodes = [];
  const listeners = new Map();
  globalThis.VTTCue = class { constructor(start, end, text) { Object.assign(this, { startTime: start, endTime: end, text }); } };
  globalThis.document = {
    createElement: () => ({
      track: {
        mode: 'disabled', cues: [],
        addCue(c) { this.cues.push(c); },
      },
      remove() { const i = nodes.indexOf(this); if (i >= 0) nodes.splice(i, 1); },
    }),
  };
  globalThis.fetch = async (url) => {
    fetchedUrls.push(String(url));
    if (String(url).endsWith('en.m3u8')) {
      return new Response('#EXTM3U\n#EXTINF:6,\nen_0.vtt\n#EXTINF:6,\nen_1.vtt\n#EXT-X-ENDLIST\n', { status: 200 });
    }
    if (String(url).endsWith('ja.m3u8')) {
      return new Response('#EXTM3U\n#EXTINF:6,\nja_0.vtt\n#EXT-X-ENDLIST\n', { status: 200 });
    }
    return new Response('WEBVTT\n\n00:00:01.000 --> 00:00:03.000\nHello\n', { status: 200 });
  };
  const video = {
    currentTime: 0,
    textTracks: { addEventListener() {}, removeEventListener() {} },
    append(n) { nodes.push(n); },
    addEventListener(name, fn) { listeners.set(name, fn); },
    removeEventListener(name) { listeners.delete(name); },
  };
  try {
    const tracks = [
      { NAME: 'English', LANGUAGE: 'en', DEFAULT: 'YES', CHARACTERISTICS: 'public.accessibility.describes-music-and-sound', url: 'https://cdn.test/en.m3u8' },
      { NAME: 'Japanese', LANGUAGE: 'ja', DEFAULT: 'NO', url: 'https://cdn.test/ja.m3u8' },
    ];
    const player = new webvtt.WebVttPlayer(video, tracks);
    await new Promise((r) => setTimeout(r, 30));
    assert.equal(nodes.length, 2);
    assert.equal(nodes[0].kind, 'captions');
    assert.equal(nodes[0].track.mode, 'showing');
    assert.equal(nodes[1].kind, 'subtitles');
    assert.equal(nodes[1].track.mode, 'disabled');
    assert.ok(fetchedUrls.includes('https://cdn.test/en.m3u8'));
    assert.ok(!fetchedUrls.includes('https://cdn.test/ja.m3u8'));
    nodes[0].onload();
    assert.equal(nodes[0].track.cues.length, 1);
    assert.equal(nodes[0].track.cues[0].text, 'Hello');

    player.select(tracks[1]);
    await new Promise((r) => setTimeout(r, 30));
    assert.equal(nodes[0].track.mode, 'disabled');
    assert.equal(nodes[1].track.mode, 'showing');
    assert.ok(fetchedUrls.includes('https://cdn.test/ja.m3u8'));

    player.destroy();
    assert.equal(nodes.length, 0);
  } finally {
    globalThis.fetch = realFetch;
    globalThis.document = realDoc;
    globalThis.VTTCue = realCue;
  }
});

test('parseRadioMaster handles audio GROUP-ID bitrates, sorting, subtitles, and backup deduplication', () => {
  const charliMaster = `#EXTM3U
#EXT-X-MEDIA:TYPE=AUDIO,GROUP-ID="aac_40",NAME="Audio",LANGUAGE="en",DEFAULT=YES,CHANNELS="2",URI="/v1/40/index.m3u8"
#EXT-X-MEDIA:TYPE=AUDIO,GROUP-ID="aac_256",NAME="Audio",LANGUAGE="en",DEFAULT=YES,CHANNELS="2",URI="/v1/256/index.m3u8"
#EXT-X-MEDIA:TYPE=AUDIO,GROUP-ID="aac_96",NAME="Audio",LANGUAGE="en",DEFAULT=YES,CHANNELS="2",URI="/v1/96/index.m3u8"
#EXT-X-MEDIA:TYPE=SUBTITLES,GROUP-ID="cc",NAME="English",LANGUAGE="en",URI="/v1/vtt/index.m3u8"
#EXT-X-MEDIA:TYPE=CLOSED-CAPTIONS,GROUP-ID="c608",NAME="CC1",LANGUAGE="en",INSTREAM-ID="CC1"
#EXT-X-STREAM-INF:BANDWIDTH=2256000,RESOLUTION=960x540,CODECS="avc1.64001f,mp4a.40.2",AUDIO="aac_256",SUBTITLES="cc"
/v1/2000/index.m3u8
#EXT-X-STREAM-INF:BANDWIDTH=8756000,RESOLUTION=1920x1080,CODECS="avc1.640028,mp4a.40.2",AUDIO="aac_256",SUBTITLES="cc"
/v1/8500/index.m3u8`;
  const parsed = radio.parseRadioMaster(charliMaster, 'https://events.applemusic.com/fps/master.m3u8');
  assert.deepEqual(parsed.audios.map((a) => a.bitrateKbps), [256, 96, 40]);
  assert.equal(parsed.videos[0].RESOLUTION, '1920x1080');
  assert.equal(parsed.subtitles.length, 1);
  assert.equal(parsed.subtitles[0].url, 'https://events.applemusic.com/v1/vtt/index.m3u8');
  assert.equal(parsed.captions.length, 1);
  assert.equal(radio.radioSubtitlesFor(parsed.videos[0], parsed.subtitles).length, 1);

  const am1Master = `#EXTM3U
#EXT-X-STREAM-INF:CODECS="mp4a.40.2",AVERAGE-BANDWIDTH=281600,BANDWIDTH=281600,AUDIO="audio_0"
https://liveradio.music.apple.com/primary_256.m3u8
#EXT-X-STREAM-INF:CODECS="mp4a.40.5",AVERAGE-BANDWIDTH=70400,BANDWIDTH=70400,AUDIO="audio_1"
https://liveradio.music.apple.com/primary_64.m3u8
#EXT-X-STREAM-INF:CODECS="mp4a.40.2",AVERAGE-BANDWIDTH=281600,BANDWIDTH=281600,AUDIO="audio_0"
https://liveradiobackup.music.apple.com/backup_256.m3u8
#EXT-X-STREAM-INF:CODECS="mp4a.40.5",AVERAGE-BANDWIDTH=70400,BANDWIDTH=70400,AUDIO="audio_1"
https://liveradiobackup.music.apple.com/backup_64.m3u8`;
  const am1 = radio.parseRadioMaster(am1Master, 'https://itsliveradio.apple.com/index.m3u8');
  assert.equal(am1.audios.length, 2);
  assert.deepEqual(am1.audios[0].fallbacks, ['https://liveradiobackup.music.apple.com/backup_256.m3u8']);
  assert.deepEqual(am1.audios[1].fallbacks, ['https://liveradiobackup.music.apple.com/backup_64.m3u8']);
});

test('parseRadioMedia supports unencrypted adts/ts, rejects encrypted non-fmp4, and detects /nogeo/', () => {
  const adts = radio.parseRadioMedia('#EXTM3U\n#EXT-X-TARGETDURATION:10\n#EXTINF:9.98,\n1.aac\n', 'https://radio.test/live/pl.m3u8');
  assert.equal(adts.format, 'adts');
  assert.equal(adts.ended, false);

  const ts = radio.parseRadioMedia('#EXTM3U\n#EXT-X-TARGETDURATION:6\n#EXTINF:6.4,\nseg-1.ts\n', 'https://radio.test/live/pl.m3u8');
  assert.equal(ts.format, 'ts');

  assert.throws(
    () => radio.parseRadioMedia('#EXTM3U\n#EXT-X-KEY:METHOD=SAMPLE-AES,URI="data:;base64,AAAA"\n#EXTINF:6,\nseg-1.ts\n', 'https://radio.test/pl.m3u8'),
    /Encrypted non-fMP4/,
  );

  assert.equal(radio.isGeoblockedRadioUrl('https://events.applemusic.com/fps/nogeo/master.m3u8'), true);
  assert.equal(radio.isGeoblockedRadioUrl('https://events.applemusic.com/fps/eu7/master.m3u8'), false);
  assert.equal(radio.isGeoblockedRadioUrl('https://example.com/nogeo/master.m3u8'), false);
});

test('stripId3 and demuxTsAudio extract clean ADTS payloads', () => {
  const titleBytes = Buffer.from('\x03Song Title', 'utf8');
  const frame = Buffer.concat([Buffer.from('TIT2'), u32(titleBytes.length), Buffer.from([0, 0]), titleBytes]);
  const tagHeader = Buffer.from([0x49, 0x44, 0x33, 0x04, 0x00, 0x00, 0x00, 0x00, 0x00, frame.length]);
  const adtsBody = Buffer.from([0xff, 0xf1, 0x50, 0x80, 0x02, 0x1f, 0xfc]);
  const stripped = radio.stripId3(new Uint8Array(Buffer.concat([tagHeader, frame, adtsBody])));
  assert.deepEqual(Buffer.from(stripped.data), adtsBody);
  assert.equal(stripped.emsgs[0].id3.title, 'Song Title');

  // Synthetic 188-byte MPEG-TS: PAT (PID 0) -> PMT (PID 0x20) -> ADTS audio PES (PID 0x22, stream_type 0x0f)
  const makeTs = (pid, pusi, payload) => {
    const pkt = Buffer.alloc(188, 0xff);
    pkt[0] = 0x47;
    pkt[1] = (pusi ? 0x40 : 0) | ((pid >> 8) & 0x1f);
    pkt[2] = pid & 0xff;
    pkt[3] = 0x10;
    payload.copy(pkt, 4);
    return pkt;
  };
  const pat = Buffer.from([0x00, 0x00, 0xb0, 0x0d, 0x00, 0x01, 0xc1, 0x00, 0x00, 0x00, 0x01, 0xe0, 0x20, 0x00, 0x00, 0x00, 0x00]);
  const pmt = Buffer.from([0x00, 0x02, 0xb0, 0x12, 0x00, 0x01, 0xc1, 0x00, 0x00, 0xe0, 0x22, 0xf0, 0x00, 0x0f, 0xe0, 0x22, 0xf0, 0x00, 0x00, 0x00, 0x00, 0x00]);
  const pes = Buffer.concat([Buffer.from([0x00, 0x00, 0x01, 0xc0, 0x00, 0x00, 0x80, 0x80, 0x05, 0x21, 0x00, 0x01, 0x00, 0x01]), adtsBody]);
  const tsStream = new Uint8Array(Buffer.concat([makeTs(0, true, pat), makeTs(0x20, true, pmt), makeTs(0x22, true, pes)]));
  const demuxed = radio.demuxTsAudio(tsStream);
  assert.deepEqual(Buffer.from(demuxed.subarray(0, adtsBody.length)), adtsBody);
});

test('parseAppleLink recognizes station and radio links', () => {
  assert.equal(
    parseAppleLink('https://music.apple.com/us/station/charli-xcx-apple-music-live/ra.6834006511'),
    'https://music.apple.com/us/station/charli-xcx-apple-music-live/ra.6834006511',
  );
  assert.equal(
    parseAppleLink('https://music.apple.com/jp/station/ra.u-0cdc0264'),
    'https://music.apple.com/jp/station/_/ra.u-0cdc0264',
  );
  assert.equal(
    parseAppleLink('https://music.apple.com/jp/station/discovery/ra.q-GAI6IDBjZGM'),
    'https://music.apple.com/jp/station/discovery/ra.q-GAI6IDBjZGM',
  );
  assert.equal(parseAppleLink('https://music.apple.com/us/radio'), 'https://music.apple.com/us/radio');
});
