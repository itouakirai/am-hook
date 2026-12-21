// Offline unit tests for web/download/cli-command.mjs
import test from 'node:test';
import assert from 'node:assert/strict';
import {
  PREFETCH_KEY_HEX,
  bytesToHex,
  decodeDataUriHex,
  isAtmosCodec,
  stripUrlHash,
  analyzePlaylist,
  cleanSaveName,
  defaultSaveName,
  quoteArg,
  availableModes,
  buildCommand,
} from '../../web/download/cli-command.mjs';

test('helpers: hex, data URI KID, codec detection, hash stripping, and save names', () => {
  assert.equal(bytesToHex(new Uint8Array([0x00, 0x0f, 0xa1, 0xff])), '000fa1ff');
  assert.equal(decodeDataUriHex('data:;base64,AAAAAF2JT1MAHfdbtyOvVQ=='), '000000005d894f53001df75bb723af55');
  assert.equal(decodeDataUriHex('skd://itunes.apple.com/p1/c6'), '');
  assert.equal(isAtmosCodec('ec-3'), true);
  assert.equal(isAtmosCodec('alac'), false);
  assert.equal(isAtmosCodec('mp4a.40.2'), false);
  assert.equal(stripUrlHash('https://aod.test/track.m3u8#adamId=123'), 'https://aod.test/track.m3u8');
  assert.equal(cleanSaveName('My Song.m4a'), 'My Song');
  assert.equal(cleanSaveName('---flag-name'), 'flag-name');
  assert.equal(cleanSaveName('   ', '1468058171'), '1468058171');
  assert.equal(defaultSaveName({ attributes: { artistName: 'Taylor Swift', name: 'Cruel Summer' } }, '1468058171'), 'Taylor Swift - Cruel Summer');
  assert.equal(defaultSaveName({ attributes: { name: 'Solo' } }, '9'), 'Solo');
  assert.equal(defaultSaveName(null, '9'), '9');
});

test('quoteArg escapes shell-special characters safely', () => {
  const tricky = `A$AP Rocky - It's (Live) & "Raw"`;
  assert.equal(quoteArg(tricky, 'pwsh'), `'A$AP Rocky - It''s (Live) & "Raw"'`);
  assert.equal(quoteArg(tricky, 'bash'), `'A$AP Rocky - It'\\''s (Live) & "Raw"'`);
  assert.equal(quoteArg(tricky, 'cmd'), `"A$AP Rocky - It's (Live) & Raw"`);
});

test('analyzePlaylist groups contiguous segment runs accurately', () => {
  // Typical 2-run FairPlay: segment 0 prefetch, 1..3 track
  const fp2 = analyzePlaylist({
    cenc: false,
    url: 'https://aod.test/t.mp4',
    segments: [{ key: 'prefetch' }, { key: 'track' }, { key: 'track' }, { key: 'track' }],
  });
  assert.equal(fp2.needsSplit, true);
  assert.equal(fp2.hasPrefetch, true);
  assert.equal(fp2.hasTrackKey, true);
  assert.deepEqual(fp2.runs, [
    { key: 'prefetch', start: 0, end: 0, toEnd: false },
    { key: 'track', start: 1, end: 3, toEnd: true },
  ]);

  // Multi-prefetch FairPlay: 0..1 prefetch, 2..4 track
  const fpMulti = analyzePlaylist({
    cenc: false,
    url: 'https://aod.test/t.mp4',
    segments: [{ key: 'prefetch' }, { key: 'prefetch' }, { key: 'track' }, { key: 'track' }, { key: 'track' }],
  });
  assert.equal(fpMulti.needsSplit, true);
  assert.deepEqual(fpMulti.runs, [
    { key: 'prefetch', start: 0, end: 1, toEnd: false },
    { key: 'track', start: 2, end: 4, toEnd: true },
  ]);

  // Prefetch-only short FairPlay track
  const fpOnly = analyzePlaylist({
    cenc: false,
    url: 'https://aod.test/short.mp4',
    segments: [{ key: 'prefetch' }],
  });
  assert.equal(fpOnly.needsSplit, false);
  assert.equal(fpOnly.hasPrefetch, true);
  assert.equal(fpOnly.hasTrackKey, false);
  assert.deepEqual(fpOnly.runs, [{ key: 'prefetch', start: 0, end: 0, toEnd: true }]);

  // Unencrypted
  const clear = analyzePlaylist({
    cenc: false,
    url: 'https://aod.test/clear.mp4',
    segments: [{ key: null }, { key: null }],
  });
  assert.equal(clear.needsSplit, false);
  assert.equal(clear.hasPrefetch, false);
  assert.equal(clear.hasTrackKey, false);

  // Widevine CENC
  const wv = analyzePlaylist({
    cenc: true,
    keyUri: 'data:;base64,AAAAAF2JT1MAHfdbtyOvVQ==',
    url: 'https://aod.test/wv.mp4#adamId=1569279827',
    segments: [{ key: 'track' }, { key: 'track' }],
  });
  assert.equal(wv.cenc, true);
  assert.equal(wv.needsSplit, false);
  assert.equal(wv.kidHex, '000000005d894f53001df75bb723af55');
  assert.equal(wv.mp4Url, 'https://aod.test/wv.mp4');
  assert.deepEqual(availableModes(wv), ['re-single', 'ffmpeg-direct']);
  assert.deepEqual(availableModes(fp2), ['re-merge', 're-ffmpeg']);
});

test('buildCommand generates FairPlay re-merge and re-ffmpeg commands across shells and layouts', () => {
  const trackKey = 'eb9699f61e836c94f4e58189e6534afa';
  const analysis = analyzePlaylist({
    cenc: false,
    url: 'https://aod.test/alac.mp4',
    segments: [{ key: 'prefetch' }, { key: 'track' }, { key: 'track' }],
  });
  const baseSpec = {
    adamId: '1468058171',
    m3u8Url: 'https://aod.test/alac.m3u8',
    codecs: 'alac',
    analysis,
    keyHex: trackKey,
  };

  // PowerShell re-merge multi-line with cleanup
  const pwsh = buildCommand(baseSpec, { shell: 'pwsh', mode: 're-merge', layout: 'multi', cleanup: true, saveName: `A$AP - It's (Live)` });
  assert.equal(pwsh.hasTempFiles, true);
  assert.equal(pwsh.steps.length, 4);
  assert.match(pwsh.steps[0], new RegExp(`--custom-range 0-0 --key 1:${PREFETCH_KEY_HEX} --save-name '_am_1468058171_p0'`));
  assert.match(pwsh.steps[1], new RegExp(`--custom-range 1- --key 1:${trackKey} --save-name '_am_1468058171_p1'`));
  assert.equal(pwsh.steps[2], `n-m3u8dl-re merge -i '_am_1468058171_p0.m4a' -i '_am_1468058171_p1.m4a' -o 'A$AP - It''s (Live).m4a' --overwrite`);
  assert.equal(pwsh.steps[3], `Remove-Item -Force '_am_1468058171_p0.m4a', '_am_1468058171_p1.m4a'`);
  assert.equal(pwsh.command, pwsh.steps.join('\n'));

  // PowerShell single-line joins with '; '
  const pwshOne = buildCommand(baseSpec, { shell: 'pwsh', mode: 're-merge', layout: 'single', cleanup: false, saveName: 'Song' });
  assert.equal(pwshOne.steps.length, 3);
  assert.ok(pwshOne.command.includes('; '));
  assert.ok(!pwshOne.command.includes('Remove-Item'));

  // Bash multi-line joins with ' && \\\n'
  const bash = buildCommand(baseSpec, { shell: 'bash', mode: 're-ffmpeg', layout: 'multi', cleanup: true, saveName: '测试 - Song' });
  assert.equal(bash.steps.length, 5);
  assert.equal(bash.steps[2], `printf "file '%s'\\n" '_am_1468058171_p0.m4a' '_am_1468058171_p1.m4a' > '_am_1468058171.txt'`);
  assert.match(bash.steps[3], /ffmpeg -y -f concat -safe 0 -i '_am_1468058171\.txt' -c copy -movflags \+faststart -f mp4 '测试 - Song\.m4a'/);
  assert.equal(bash.steps[4], `rm -f '_am_1468058171_p0.m4a' '_am_1468058171_p1.m4a' '_am_1468058171.txt'`);
  assert.ok(bash.command.includes(' && \\\n'));

  // CMD re-ffmpeg single-line
  const cmd = buildCommand(baseSpec, { shell: 'cmd', mode: 're-ffmpeg', layout: 'single', cleanup: true, saveName: 'A & "B"' });
  assert.equal(cmd.steps[2], `(echo file '_am_1468058171_p0.m4a'& echo file '_am_1468058171_p1.m4a') > "_am_1468058171.txt"`);
  assert.match(cmd.steps[3], /"A & _B_\.m4a"/);
  assert.match(cmd.steps[4], /^del \/f \/q /);
  assert.ok(cmd.command.includes(' && '));

  // Dolby Atmos re-merge routes through .mp4 then moves to .m4a
  const atmos = buildCommand({ ...baseSpec, codecs: 'ec-3' }, { shell: 'pwsh', mode: 're-merge', layout: 'multi', cleanup: true, saveName: 'Atmos Track' });
  assert.equal(atmos.atmos, true);
  assert.equal(atmos.steps[2], `n-m3u8dl-re merge -i '_am_1468058171_p0.m4a' -i '_am_1468058171_p1.m4a' -o '_am_1468058171.mp4' --overwrite`);
  assert.equal(atmos.steps[3], `Move-Item -Force '_am_1468058171.mp4' 'Atmos Track.m4a'`);
  assert.equal(atmos.steps[4], `Remove-Item -Force '_am_1468058171_p0.m4a', '_am_1468058171_p1.m4a'`);

  // Dolby Atmos re-ffmpeg writes -f mp4 directly to .m4a
  const atmosFf = buildCommand({ ...baseSpec, codecs: 'ec-3' }, { shell: 'bash', mode: 're-ffmpeg', layout: 'multi', cleanup: true, saveName: 'Atmos' });
  assert.match(atmosFf.steps[3], /-f mp4 'Atmos\.m4a'/);
  assert.ok(!atmosFf.command.includes('mv -f'));

  // Single-key prefetch-only FairPlay skips --custom-range
  const singleFp = analyzePlaylist({ cenc: false, url: 'https://aod.test/s.mp4', segments: [{ key: 'prefetch' }] });
  const singleRes = buildCommand({ adamId: '7', m3u8Url: 'https://aod.test/s.m3u8', codecs: 'alac', analysis: singleFp, keyHex: '' }, { shell: 'pwsh', mode: 're-merge', cleanup: true, saveName: 'Short' });
  assert.ok(!singleRes.command.includes('--custom-range'));
  assert.match(singleRes.steps[0], new RegExp(`--key 1:${PREFETCH_KEY_HEX} --save-name '_am_7_raw'`));
  assert.equal(singleRes.steps[1], `n-m3u8dl-re merge -i '_am_7_raw.m4a' -o 'Short.m4a' --overwrite`);
  assert.equal(singleRes.steps[2], `Remove-Item -Force '_am_7_raw.m4a'`);
});

test('buildCommand generates Widevine re-single and ffmpeg-direct commands', () => {
  const analysis = analyzePlaylist({
    cenc: true,
    keyUri: 'data:;base64,AAAAAF2JT1MAHfdbtyOvVQ==',
    url: 'https://aod-ssl.test/wv.mp4#adamId=1569279827',
    segments: [{ key: 'track' }, { key: 'track' }],
  });
  const spec = {
    adamId: '1569279827',
    m3u8Url: 'https://aod-ssl.test/wv.m3u8#adamId=1569279827',
    codecs: 'mp4a.40.2',
    analysis,
    keyHex: '2685081b08d2ef9855a2ec61f617602f',
  };

  const reSingle = buildCommand(spec, { shell: 'bash', mode: 're-single', saveName: 'WV Song' });
  assert.equal(reSingle.hasTempFiles, false);
  assert.equal(reSingle.steps.length, 1);
  assert.equal(reSingle.command, `n-m3u8dl-re 'https://aod-ssl.test/wv.m3u8' --auto-select --key 000000005d894f53001df75bb723af55:2685081b08d2ef9855a2ec61f617602f --save-name 'WV Song'`);

  const ff = buildCommand(spec, { shell: 'pwsh', mode: 'ffmpeg-direct', saveName: 'WV Song' });
  assert.equal(ff.hasTempFiles, false);
  assert.equal(ff.steps.length, 1);
  assert.equal(ff.command, `ffmpeg -y -decryption_key 2685081b08d2ef9855a2ec61f617602f -i 'https://aod-ssl.test/wv.mp4' -c copy -movflags +faststart -f mp4 'WV Song.m4a'`);
});
