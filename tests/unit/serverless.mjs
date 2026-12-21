// Run with: node --test tests/serverless.mjs
// Offline: covers the serverless backend (serverless/core.mjs, the Cloudflare entry and the Vercel entry) with a stubbed
// global fetch, and checks that scripts/build-static.mjs lays out web/ the way src/assets.rs serves it.
import assert from 'node:assert/strict';
import { execFileSync } from 'node:child_process';
import fs from 'node:fs';
import os from 'node:os';
import path from 'node:path';
import { test } from 'node:test';
import { fileURLToPath } from 'node:url';

import vercel from '../../api/handler.mjs';
import worker from '../../serverless/cloudflare.mjs';
import {
  cooldownStrike, extractScriptPath, extractToken, handle, isAppleHttps, isPagePath, normalizeKeyData, refreshDelay, resetTokenCache, SECURITY_HEADERS, validCatalogPath,
  validLicenseUrl, validRecommendationId, validStationId, VERSION, withSecurityHeaders, wrapperConfig,
} from '../../serverless/core.mjs';

const root = path.join(path.dirname(fileURLToPath(import.meta.url)), '..', '..');
const b64 = (value) => Buffer.from(JSON.stringify(value)).toString('base64url');
const jwt = (payload) => `${b64({ alg: 'ES256', typ: 'JWT' })}.${b64(payload)}.signature-0123`;
const realFetch = globalThis.fetch;

/** Replace global fetch with `routes(url, init)`; returns the list of requests made */
function stub(routes) {
  const calls = [];
  globalThis.fetch = async (input, init = {}) => {
    const url = String(input);
    const headers = Object.fromEntries(new Headers(init.headers).entries());
    calls.push({ url, headers, method: init.method || 'GET', body: init.body, redirect: init.redirect });
    const response = await routes(url, { ...init, headers });
    if (!response) throw new Error(`unexpected request to ${url}`);
    return response;
  };
  return calls;
}
const reply = (body, init) => new Response(typeof body === 'string' ? body : JSON.stringify(body), init);
const get = (pathAndQuery, env, platform) => handle(new Request(`https://site.test${pathAndQuery}`), env, platform);

test.afterEach(() => { globalThis.fetch = realFetch; resetTokenCache(); });

/** music.apple.com with a scrapeable token, and an amp-api that only accepts `valid` */
function apple({ token, valid = token, body = { data: [] } }) {
  return (url, init) => {
    if (url === 'https://music.apple.com/us/browse') return reply('<script type="module" crossorigin src="/assets/index~abc123.js"></script>');
    if (url === 'https://music.apple.com/assets/index~abc123.js') return reply(`const a="x",b="${typeof token === 'function' ? token() : token}";`);
    if (url.startsWith('https://amp-api-edge.music.apple.com/')) {
      return init.headers.authorization === `Bearer ${valid}` ? reply(body) : reply({ errors: [{ title: 'Forbidden' }] }, { status: 403 });
    }
    return null;
  };
}

test('token helpers match src/amp.rs', () => {
  const html = '<script type="module" crossorigin src="/assets/index~1c4278bfb3.js"></script><script nomodule src="/assets/index-legacy~dc41388d00.js"></script>';
  assert.equal(extractScriptPath(html), '/assets/index~1c4278bfb3.js');
  assert.equal(extractScriptPath('<script src="/assets/index-legacy~dc41388d00.js">'), null);
  const js = 'const yo="2638.11.0-external",Ua="eyJ0eXAiOiJKV1QiLCJhbGci.eyJpc3MiOiJBTVBXZWJQbGF5.sig_nature-0123",b="eyJzZWNvbmQi.eyJzZWNvbmQiOjF9.abcdefghijkl";';
  assert.equal(extractToken(js), 'eyJ0eXAiOiJKV1QiLCJhbGci.eyJpc3MiOiJBTVBXZWJQbGF5.sig_nature-0123');
  assert.equal(extractToken('no token here'), null);

  const now = 1_000_000;
  assert.equal(refreshDelay(jwt({ exp: 1_007_200 }), now), 3600);
  assert.equal(refreshDelay(jwt({ exp: 9_000_000 }), now), 12 * 3600);
  assert.equal(refreshDelay(jwt({ exp: 1_000_100 }), now), 60);
  assert.equal(refreshDelay(jwt({ iss: 'x' }), now), 12 * 3600);
  assert.equal(refreshDelay('not-a-jwt', now), 12 * 3600);
});

test('path checks match src/amp.rs, src/state.rs and src/links.rs', () => {
  for (const ok of ['us/search', 'cn/search/suggestions', 'us/songs/1468058171', 'cn/rooms/6818358937/contents']) assert(validCatalogPath(ok), ok);
  for (const bad of ['', '../me/library', 'us/search?x', 'us/%2e%2e/x']) assert(!validCatalogPath(bad), bad);

  assert(isAppleHttps(new URL('https://play.itunes.apple.com/a.m3u8')));
  for (const bad of ['http://apple.com/a', 'https://apple.com:8443/a', 'https://user@apple.com/a', 'https://notapple.com/a', 'https://apple.com.evil.test/a']) {
    assert(!isAppleHttps(new URL(bad)), bad);
  }

  for (const page of [
    '/', '/new', '/new/top-charts', '/new/top-charts/music-videos', '/settings', '/settings/', '/library', '/library/songs', '/library/all-playlists/',
    '/library/artists/Taylor%20Swift', '/library/playlist/p.A1b2_c3-d4', '/library/favorite-songs', '/library/playlist-folder/f.Ab3_x',
    '/https://music.apple.com/us/song/name/123', '/https://music.apple.com/cn/music-video/x/1836358807',
    '/https://music.apple.com/cn/post/6814689986', '/https://music.apple.com/cn/album/1561058084',
    '/https://music.apple.com/us/playlist/mix/pl.u-AkAmPlyUxqvoZ7', '/https://music.apple.com/us/artist/159260351',
    '/https://music.apple.com/cn/new', '/https://music.apple.com/cn/new/top-charts/songs', '/https://music.apple.com/us/multi-room/1532467784',
    '/https://music.apple.com/us/curator/1019400049', '/https:/music.apple.com/us/album/lover/1468058165',
    '/radio', '/https://music.apple.com/cn/radio', '/https://music.apple.com/us/station/apple-music-1/ra.978194965',
    '/https://music.apple.com/cn/station/ra.686227433', '/home', '/home/', '/home/see-all/7-2Tqlz47h9yro', '/https://music.apple.com/cn/home',
  ]) assert(isPagePath(page), page);
  for (const other of [
    '/new/other', '/new/top-charts/x', '/top-charts', '/settings/x', '/library/other', '/library/playlist/pl.123', '/library/artists/a/b',
    '/https://music.apple.com/us/album/name/abc', '/https://music.apple.com/us/music-video/123', '/https://music.apple.com/us/room/abc',
    '/https://music.apple.com/cn/new/top-charts/stations', '/http://music.apple.com/us/song/name/123', '/https://example.com/us/song/name/123',
    '/assets/missing.js', '/favicon.ico', '/radio/x', '/https://music.apple.com/us/station/apple-music-1',
    '/home/x', '/home/see-all/', '/https://music.apple.com/cn/home/x',
  ]) assert(!isPagePath(other), other);

  for (const ok of ['ra.978194965', 'ra.u-5e1a0b_x']) assert(validStationId(ok), ok);
  for (const bad of ['ra.', 'pl.123', 'ra.1/../x']) assert(!validStationId(bad), bad);
  for (const ok of ['7-2Tqlz47h9yro', '19-5PhiYeah6j7F6y52tWymLI']) assert(validRecommendationId(ok), ok);
  for (const bad of ['', '7-2/../x', 'a b']) assert(!validRecommendationId(bad), bad);
  assert(validLicenseUrl('https://play.itunes.apple.com/WebObjects/MZPlay.woa/web/radio/versions/1/license'));
  assert(validLicenseUrl('https://play.itunes.apple.com/v1/hls/anonymous/streaming-key-delivery'));
  for (const bad of ['https://example.com/v1/radio/streaming-key-delivery', 'http://play.itunes.apple.com/WebObjects/MZPlay.woa/wa/acquireWebPlaybackLicense',
    'https://play.itunes.apple.com/x/v1/hls/streaming-key-delivery',
    'https://play.itunes.apple.com/WebObjects/MZPlay.woa/wa/other']) assert(!validLicenseUrl(bad), bad);
});

test('station endpoints relay the media-user-token without caching', async () => {
  const token = jwt({ exp: Math.floor(Date.now() / 1000) + 86400 });
  const base = apple({ token });
  const calls = stub((url, init) => {
    if (url.startsWith('https://amp-api.music.apple.com/') || url.startsWith('https://play.itunes.apple.com/')) return reply({ data: [], status: 0 });
    return base(url, init);
  });
  const user = { 'x-media-user-token': '0.Abc+/=' };
  const send = (pathAndQuery, init = {}) => handle(new Request(`https://site.test${pathAndQuery}`, { ...init, headers: { ...user, ...init.headers } }));

  assert.equal((await handle(new Request('https://site.test/station/storefront'))).status, 401);
  const next = await send('/station/next-tracks/ra.686227433?limit=10', { method: 'POST' });
  assert.equal(next.status, 200);
  assert.equal(next.headers.get('cache-control'), 'no-store');
  let call = calls.at(-1);
  assert.equal(call.url, 'https://amp-api.music.apple.com/v1/me/stations/next-tracks/ra.686227433?limit=10');
  assert.equal(call.method, 'POST');
  assert.equal(call.headers['media-user-token'], '0.Abc+/=');
  assert.equal(call.headers.authorization, `Bearer ${token}`);
  assert.equal(call.redirect, 'manual');

  assert.equal((await send('/station/assets?id=ra.978194965&kind=radioStation&keyFormat=web')).status, 200);
  assert.equal(calls.at(-1).url, 'https://amp-api.music.apple.com/v1/play/assets?id=ra.978194965&kind=radioStation&keyFormat=web');
  assert.equal((await send('/station/next-tracks/pl.1', { method: 'POST' })).status, 400);
  assert.equal((await send('/station/catalog/cn/stations?filter%5Bidentity%5D=personal')).status, 200);
  assert.equal(calls.at(-1).url, 'https://amp-api.music.apple.com/v1/catalog/cn/stations?filter%5Bidentity%5D=personal');
  assert.equal((await send('/station/catalog/us/a..b')).status, 400);
  assert.equal((await send('/station/recent?limit=30')).status, 200);
  assert.equal(calls.at(-1).url, 'https://amp-api.music.apple.com/v1/me/recent/radio-stations?limit=30');
  assert.equal((await send('/station/recommendations?name=listen-now&platform=web')).status, 200);
  assert.equal(calls.at(-1).url, 'https://amp-api.music.apple.com/v1/me/recommendations?name=listen-now&platform=web');
  assert.equal((await send('/station/recommendations/7-2Tqlz47h9yro/see-all?platform=web')).status, 200);
  assert.equal(calls.at(-1).url, 'https://amp-api.music.apple.com/v1/me/recommendations/7-2Tqlz47h9yro/view/see-all?platform=web');
  assert.equal((await send('/station/recommendations/a%20b/see-all')).status, 400);

  const licenseUrl = 'https://play.itunes.apple.com/WebObjects/MZPlay.woa/web/radio/versions/1/license';
  const body = { adamId: 'ra.978194965', challenge: 'AAAA', uri: 'data:;base64,AA==', 'key-system': 'com.widevine.alpha' };
  const license = await send('/station/license', { method: 'POST', body: JSON.stringify({ url: licenseUrl, body, renewal: true }), headers: { 'content-type': 'application/json' } });
  assert.equal(license.status, 200);
  call = calls.at(-1);
  assert.equal(call.url, licenseUrl);
  assert.equal(call.headers['x-apple-music-user-token'], '0.Abc+/=');
  assert.equal(call.headers['x-apple-renewal'], 'true');
  assert.deepEqual(JSON.parse(call.body), body);
  const count = calls.length;
  const bad = await send('/station/license', { method: 'POST', body: JSON.stringify({ url: 'https://example.com/x', body }) });
  assert.equal(bad.status, 400);
  assert.equal(calls.length, count, 'no request for an invalid license server');
});

test('media-user-token is stored in an HttpOnly cookie and read back from it', async () => {
  const token = jwt({ exp: Math.floor(Date.now() / 1000) + 86400 });
  const base = apple({ token });
  const calls = stub((url, init) => (url.startsWith('https://amp-api.music.apple.com/') ? reply({ data: [] }) : base(url, init)));
  const post = (origin, body, extra = {}) => handle(new Request(`${origin}/station/token`, {
    method: 'POST', body: JSON.stringify(body), headers: { 'content-type': 'application/json', origin, 'sec-fetch-site': 'same-origin', ...extra },
  }));

  const secure = await post('https://site.test', { token: ' 0.Abc+/= ' });
  assert.equal(secure.status, 204);
  assert.equal(secure.headers.get('cache-control'), 'no-store');
  assert.equal(secure.headers.get('set-cookie'), `__Host-am-mut=0.Abc+/=; Path=/; Max-Age=${180 * 24 * 3600}; HttpOnly; SameSite=Strict; Secure`);
  const plain = await post('http://192.168.1.2:8080', { token: '0.Abc' });
  assert.match(plain.headers.get('set-cookie'), /^am-mut=0\.Abc; Path=\/; Max-Age=\d+; HttpOnly; SameSite=Strict$/);
  assert.equal((await post('https://site.test', { token: 'a;b' })).status, 400);
  assert.equal((await post('https://site.test', { token: '' })).status, 400);
  assert.equal((await post('https://site.test', { token: '0.Abc' }, { 'sec-fetch-site': 'cross-site' })).status, 403);

  const cleared = await handle(new Request('https://site.test/station/token', { method: 'DELETE', headers: { 'sec-fetch-site': 'same-origin' } }));
  assert.equal(cleared.status, 204);
  assert.deepEqual(cleared.headers.getSetCookie(), [
    'am-mut=; Path=/; Max-Age=0; HttpOnly; SameSite=Strict',
    '__Host-am-mut=; Path=/; Max-Age=0; HttpOnly; SameSite=Strict; Secure',
  ]);

  // 之后的电台请求从 cookie 取 token（两种名称都认）
  for (const cookie of ['theme=dark; __Host-am-mut=0.Cookie+/=', 'am-mut=0.Cookie+/=']) {
    const res = await handle(new Request('https://site.test/station/storefront', { headers: { cookie } }));
    assert.equal(res.status, 200, cookie);
    assert.equal(calls.at(-1).headers['media-user-token'], '0.Cookie+/=');
  }
});

test('security headers match vercel.json and are added to Worker responses', async () => {
  const config = JSON.parse(fs.readFileSync(path.join(root, 'vercel.json'), 'utf8'));
  const rule = config.headers.find((h) => h.source === '/(.*)');
  assert.deepEqual(Object.fromEntries(rule.headers.map(({ key, value }) => [key.toLowerCase(), value])), SECURITY_HEADERS);
  const response = withSecurityHeaders(new Response('x', { headers: { 'x-frame-options': 'SAMEORIGIN' } }));
  assert.equal(response.headers.get('x-frame-options'), 'SAMEORIGIN', 'existing headers are kept');
  assert.equal(response.headers.get('x-content-type-options'), 'nosniff');
  assert.equal(response.headers.get('content-security-policy'), SECURITY_HEADERS['content-security-policy']);
});

test('amp proxy sends the scraped developer token and reuses it', async () => {
  const token = jwt({ iss: 'AMPWebPlay', exp: Math.floor(Date.now() / 1000) + 30 * 86400 });
  const calls = stub(apple({ token, body: { results: { ok: true } } }));
  const response = await get('/amp/v1/catalog/us/search?term=a%20b&types=songs');
  assert.equal(response.status, 200);
  assert.deepEqual(await response.json(), { results: { ok: true } });
  assert.equal(response.headers.get('cache-control'), 'public, max-age=300, s-maxage=300');
  const api = calls.at(-1);
  assert.equal(api.url, 'https://amp-api-edge.music.apple.com/v1/catalog/us/search?term=a%20b&types=songs');
  assert.equal(api.headers.authorization, `Bearer ${token}`);
  assert.equal(api.headers.origin, 'https://music.apple.com');

  const storefronts = await get('/amp/v1/storefronts?limit=200');
  assert.equal(storefronts.headers.get('cache-control'), 'public, max-age=86400, s-maxage=86400');
  assert.equal((await get('/amp/v1/editorial/cn/groupings?name=music')).status, 200);
  assert.equal(calls.filter((c) => c.url.startsWith('https://music.apple.com/')).length, 2, 'token scraped once');
  assert.equal(calls.at(-1).url, 'https://amp-api-edge.music.apple.com/v1/editorial/cn/groupings?name=music');
  assert.equal((await get('/amp/v1/recommendations/cn?name=search-landing')).status, 200);
  assert.equal(calls.at(-1).url, 'https://amp-api-edge.music.apple.com/v1/recommendations/cn?name=search-landing');
});

test('amp proxy rejects bad paths and refetches a rejected token once', async () => {
  const fresh = jwt({ iss: 'AMPWebPlay', n: 2 });
  let current = jwt({ iss: 'AMPWebPlay', n: 1 });
  const calls = stub(apple({ token: () => current, valid: fresh }));
  assert.equal((await get('/amp/v1/catalog/..%2Fme/library')).status, 400);
  assert.equal((await get('/amp/v1/recommendations/us/personal-recommendation/x')), null);
  assert.equal((await get('/amp/v1/recommendations/US')).status, 400);
  assert.equal((await get(`/amp/v1/catalog/us/search?term=${'a'.repeat(5000)}`)).status, 400);
  assert.equal(await get('/amp/v1/me/library'), null);
  assert.equal(calls.length, 0, 'invalid requests never reach Apple');

  // The stale token is refused, the next scrape still returns it: one retry, then the upstream error is passed through
  const refused = await get('/amp/v1/catalog/us/songs/1');
  assert.equal(refused.status, 403);
  assert.equal(refused.headers.get('cache-control'), 'no-store');
  assert.equal(calls.filter((c) => c.url.includes('amp-api-edge')).length, 2);

  current = fresh;
  assert.equal((await get('/amp/v1/catalog/us/songs/1')).status, 200);

  globalThis.fetch = async () => { throw new Error('offline'); };
  resetTokenCache();
  const down = await get('/amp/v1/catalog/us/songs/1');
  assert.equal(down.status, 502);
  assert.match((await down.json()).msg, /^developer token unavailable/);
});

test('upstream 429 pauses forwarding to that host (same as src/amp.rs Cooldown)', async () => {
  const token = jwt({ iss: 'AMPWebPlay', n: 4 });
  const base = apple({ token });
  let edge = 0;
  stub((url, init) => {
    if (url.startsWith('https://amp-api-edge.music.apple.com/')) {
      edge += 1;
      return reply({ errors: [{ title: 'Too Many Requests' }] }, { status: 429 });
    }
    return base(url, init);
  });
  for (let i = 0; i < 3; i++) {
    const res = await get('/amp/v1/catalog/us/songs/1');
    assert.equal(res.status, 429);
    const secs = Number(res.headers.get('retry-after'));
    assert.ok(secs >= 59 && secs <= 75, String(secs));
    assert.equal(res.headers.get('cache-control'), 'no-store');
    assert.match((await res.json()).msg, /retry in/);
  }
  assert.equal(edge, 1, 'requests during the cooldown never reach Apple');
  const health = await get('/amp/health');
  assert.equal(health.status, 503);
  const state = await health.json();
  assert.ok(state.token && !state.ok && state.cooldown >= 59, JSON.stringify(state));

  resetTokenCache();
  const t0 = 1_000_000;
  assert.equal(cooldownStrike('h', t0, 0), 60_000);
  assert.equal(cooldownStrike('h', t0 + 1000, 0), 59_000, 'in-flight 429s do not escalate');
  assert.equal(cooldownStrike('h', t0 + 60_000, 0), 120_000);
  assert.equal(cooldownStrike('h', t0 + 180_000, 0.999999), 300_000);
  let now = t0 + 480_000;
  for (let i = 0; i < 10; i++) now += cooldownStrike('h', now, 0);
  assert.equal(cooldownStrike('h', now, 0), 1_800_000, 'capped at 30 min');
});

test('a shared token store spares new instances the scrape', async () => {
  const token = jwt({ iss: 'AMPWebPlay', n: 3 });
  const stored = [];
  const calls = stub(apple({ token }));
  const store = { saved: null, async get() { return this.saved; }, async put(value, ttl) { this.saved = value; stored.push(ttl); } };
  assert.equal((await get('/amp/v1/storefronts', {}, { tokenStore: store })).status, 200);
  assert.deepEqual(stored, [12 * 3600]);
  resetTokenCache();
  calls.length = 0;
  assert.equal((await get('/amp/v1/storefronts', {}, { tokenStore: store })).status, 200);
  assert.deepEqual(calls.map((c) => new URL(c.url).host), ['amp-api-edge.music.apple.com']);
});

test('MV master is fetched as User-Agent: AM and only follows apple.com redirects', async () => {
  const start = 'https://play.itunes.apple.com/WebObjects/MZPlay.woa/hls/master.m3u8';
  const cdn = 'https://mvod.itunes.apple.com/itunes-assets/x/master.m3u8';
  let calls = stub((url) => (url === start ? new Response(null, { status: 302, headers: { location: cdn } }) : reply('#EXTM3U\n')));
  const ok = await get(`/parse/mv-master?url=${encodeURIComponent(start)}`);
  assert.deepEqual(await ok.json(), { code: 0, data: { masterUrl: cdn, masterBody: '#EXTM3U\n' } });
  assert.deepEqual(calls.map((c) => [c.url, c.headers['user-agent'], c.redirect]), [[start, 'AM', 'manual'], [cdn, 'AM', 'manual']]);

  calls = stub(() => new Response(null, { status: 302, headers: { location: 'https://evil.test/master.m3u8' } }));
  assert.equal((await get(`/parse/mv-master?url=${encodeURIComponent(start)}`)).status, 502);
  assert.equal(calls.length, 1, 'the redirect target is never requested');

  calls = stub(() => null);
  for (const bad of ['', 'https://evil.test/a.m3u8', 'http://play.itunes.apple.com/a.m3u8', 'https://play.itunes.apple.com/a.mp4', 'not a url']) {
    assert.equal((await get(`/parse/mv-master?url=${encodeURIComponent(bad)}`)).status, 400, bad);
  }
  assert.equal(calls.length, 0);
});

test('without AM_HOOK_WRAPPER_URL the page is told to use a local wrapper-lite', async () => {
  const calls = stub(() => null);
  const host = await get('/assets/host.js');
  assert.match(host.headers.get('content-type'), /^text\/javascript/);
  assert.equal(await host.text(), `window.AM_HOOK_HOST = {"serverWrapper":false,"version":"${VERSION}"};\n`);
  const hinted = await get('/assets/host.js', { AM_HOOK_WRAPPER_HINT: ' Get a token at https://token.test \n' });
  assert.equal(await hinted.text(), `window.AM_HOOK_HOST = {"serverWrapper":false,"version":"${VERSION}","hint":"Get a token at https://token.test"};\n`);
  for (const p of ['/status', '/key?adamId=1&uri=skd://x', '/lyrics/1', '/parse/song/1', '/parse/mv/1', '/mv/webplayback/1']) {
    const response = await get(p);
    assert.equal(response.status, 501, p);
    assert.equal((await response.json()).code, 1);
  }
  const license = await handle(new Request('https://site.test/mv/license', { method: 'POST', body: '{}' }));
  assert.equal(license.status, 501);
  assert.equal(calls.length, 0);
  assert.equal(await get('/unknown'), null);
  assert.equal(await get('/https://music.apple.com/us/album/lover/1468058165'), null);
});

test('with AM_HOOK_WRAPPER_URL the wrapper-lite endpoints are relayed', async () => {
  assert.deepEqual(wrapperConfig({ AM_HOOK_WRAPPER_URL: ' https://w.test/base/ ', AM_HOOK_WRAPPER_AUTH: 'abc' }), { base: 'https://w.test/base', auth: 'Bearer abc' });
  assert.deepEqual(wrapperConfig({ AM_HOOK_WRAPPER_URL: 'https://user:p%40ss@w.test' }), { base: 'https://w.test', auth: `Basic ${btoa('user:p@ss')}` });
  assert.equal(wrapperConfig({}), null);

  const env = { AM_HOOK_WRAPPER_URL: 'https://w.test', AM_HOOK_WRAPPER_AUTH: 'Basic dXNlcjpwYXNz' };
  const master = 'https://play.itunes.apple.com/master.m3u8';
  let statusCaps = null;
  let rejectAesFormat = false;
  const calls = stub((url) => {
    const u = new URL(url);
    if (u.href === master) return reply('#EXTM3U\n');
    if (u.host !== 'w.test') return null;
    const id = u.searchParams.get('adamId');
    switch (u.pathname) {
      case '/status': return reply({ code: 0, msg: 'SUCCESS', data: { regions: ['jp', 'us'], ...(statusCaps ? { capabilities: statusCaps } : {}) } });
      case '/m3u8': return reply({ code: 0, data: { m3u8: 'https://aod.itunes.apple.com/P1.m3u8' } });
      case '/key': {
        if (rejectAesFormat && u.searchParams.get('format') === 'aes128cbc') return reply({ code: 400, msg: 'format disabled' }, { status: 400 });
        if (id === '9') return reply({ code: 5, msg: 'no key' });
        if (id === '10') return reply({ code: 0, data: { ctx: 'invalid', state: 'invalid' } });
        return reply({ code: 0, data: { arch: 'aes128cbc', key: 'Mrit4XaeJrH/uJhjUnk/xg==', iv: 'Af2ae1X7cCHsKnQh44oh9w==' } });
      }
      case '/lyrics': return id === '1' ? reply({ code: 404, msg: 'no lyrics' }) : reply({ code: 0, data: { lyrics: '<tt>lyrics</tt>' } });
      case '/webplayback': return reply({ code: 0, data: { m3u8: master } });
      case '/license': return reply({ code: 0, data: { license: 'bGljZW5zZQ==' } });
      default: return null;
    }
  });

  assert.equal(await (await get('/assets/host.js', env)).text(), `window.AM_HOOK_HOST = {"serverWrapper":true,"version":"${VERSION}"};\n`);
  const status = await get('/status', env);
  assert.deepEqual(await status.json(), { code: 0, msg: 'SUCCESS', regions: ['jp', 'us'] });
  assert.equal(calls.at(-1).headers.authorization, 'Basic dXNlcjpwYXNz');

  assert.deepEqual(await (await get('/parse/song/123', env)).json(), { code: 0, data: { masterUrl: 'https://aod.itunes.apple.com/P1.m3u8' } });
  assert.equal((await get('/parse/song/abc', env)).status, 400);

  const uri = 'skd://itunes.apple.com/P000000001/s1/e1';
  const key = await get(`/key?adamId=2&uri=${encodeURIComponent(uri)}`, env);
  assert.deepEqual(await key.json(), { arch: 'aes128cbc', key: 'Mrit4XaeJrH/uJhjUnk/xg', iv: 'Af2ae1X7cCHsKnQh44oh9w' });
  assert.equal(new URL(calls.at(-1).url).searchParams.get('uri'), uri);
  assert.equal(new URL(calls.at(-1).url).searchParams.get('format'), null);
  assert.equal((await get(`/key?adamId=9&uri=${encodeURIComponent(uri)}`, env)).status, 502);
  assert.equal((await get(`/key?adamId=10&uri=${encodeURIComponent(uri)}`, env)).status, 502);
  assert.equal((await get('/key?adamId=2&uri=skd%3A%2F%2Fitunes.apple.com%2FP000000000%2Fs1%2Fe1', env)).status, 400);
  assert.equal((await get('/key?adamId=x&uri=skd://a', env)).status, 400);

  // /status 通告支持 aes128cbc 后主动请求 format=aes128cbc，遇 400 自动回退
  statusCaps = { key: true, keyFormats: ['aes128cbc', 'x86'] };
  await get('/status', env);
  assert.equal((await get(`/key?adamId=2&uri=${encodeURIComponent(uri)}`, env)).status, 200);
  assert.equal(new URL(calls.at(-1).url).searchParams.get('format'), 'aes128cbc');
  rejectAesFormat = true;
  const before = calls.length;
  assert.equal((await get(`/key?adamId=2&uri=${encodeURIComponent(uri)}`, env)).status, 200);
  assert.deepEqual(calls.slice(before).map((c) => new URL(c.url).searchParams.get('format')), ['aes128cbc', null]);
  rejectAesFormat = false;
  statusCaps = null;

  // normalizeKeyData：支持紧凑、附加字段与损坏拒绝
  assert.deepEqual(normalizeKeyData({ aesKey: 'Mrit4XaeJrH/uJhjUnk/xg==', aesIv: 'Af2ae1X7cCHsKnQh44oh9w==' }), {
    arch: 'aes128cbc', key: 'Mrit4XaeJrH/uJhjUnk/xg', iv: 'Af2ae1X7cCHsKnQh44oh9w',
  });
  assert.throws(() => normalizeKeyData({ ctx: 'invalid', state: 'invalid' }));

  const lyrics = await get('/lyrics/2?language=zh-Hans-CN', env);
  assert.equal(await lyrics.text(), '<tt>lyrics</tt>');
  assert.match(lyrics.headers.get('content-type'), /^application\/ttml\+xml/);
  assert.equal(new URL(calls.at(-1).url).search, '?adamId=2&language=zh-Hans-CN');
  assert.equal((await get('/lyrics/1', env)).status, 404);
  assert.equal((await get('/lyrics/2?language=a%20b', env)).status, 400);

  assert.deepEqual(await (await get('/mv/webplayback/7', env)).json(), { code: 0, data: { m3u8: master } });
  assert.equal((await get('/mv/webplayback/7x', env)).status, 400);
  assert.deepEqual(await (await get('/parse/mv/7', env)).json(), { code: 0, data: { masterUrl: master, masterBody: '#EXTM3U\n' } });
  assert.equal(calls.at(-1).headers['user-agent'], 'AM');

  const post = (body) => handle(new Request('https://site.test/mv/license', { method: 'POST', body: JSON.stringify(body) }), env);
  const license = await post({ adamId: '7', challenge: 'Y2hhbGxlbmdl', uri: 'data:text/plain;base64,AAAA', 'drm-type': 'pr', extra: 1 });
  assert.deepEqual(await license.json(), { code: 0, data: { license: 'bGljZW5zZQ==' } });
  assert.deepEqual(JSON.parse(calls.at(-1).body), { adamId: '7', challenge: 'Y2hhbGxlbmdl', uri: 'data:text/plain;base64,AAAA', 'drm-type': 'pr' });
  // Widevine (AAC-LC songs) leaves drm-type out
  assert.equal((await post({ adamId: '8', challenge: 'd3Y=', uri: 'data:;base64,AAAA' })).status, 200);
  assert.deepEqual(JSON.parse(calls.at(-1).body), { adamId: '8', challenge: 'd3Y=', uri: 'data:;base64,AAAA' });
  assert.equal((await post({ adamId: '7', challenge: 'x', uri: 'https://x', 'drm-type': 'pr' })).status, 400);
  assert.equal((await post({ adamId: '7', challenge: 'x', uri: 'data:x', 'drm-type': 'wv' })).status, 400);
  assert.equal((await handle(new Request('https://site.test/mv/license', { method: 'POST', body: 'not json' }), env)).status, 400);

  globalThis.fetch = async () => { throw new Error('connection refused'); };
  assert.equal((await get('/status', env)).status, 502);
  assert.equal((await get('/mv/webplayback/7', env)).status, 502);
});

test('Cloudflare entry: caches amp responses, serves the app shell for page paths, 404s the rest', async () => {
  const token = jwt({ iss: 'AMPWebPlay', n: 4 });
  const calls = stub(apple({ token, body: { data: ['x'] } }));
  const store = new Map();
  globalThis.caches = {
    default: {
      async match(key) { return store.get(String(key))?.clone(); },
      async put(key, response) { store.set(String(key), response); },
    },
  };
  const pending = [];
  const ctx = { waitUntil: (promise) => pending.push(promise) };
  const shell = [];
  const env = { ASSETS: { fetch: async (request) => { shell.push(request.url); return reply('<!doctype html>shell'); } } };
  try {
    const first = await worker.fetch(new Request('https://cf.test/amp/v1/catalog/us/songs/1'), env, ctx);
    assert.deepEqual(await first.json(), { data: ['x'] });
    await Promise.all(pending);
    assert.equal(await store.get('https://cf.test/__am-hook/developer-token').clone().text(), token);

    calls.length = 0;
    const second = await worker.fetch(new Request('https://cf.test/amp/v1/catalog/us/songs/1'), env, ctx);
    assert.deepEqual(await second.json(), { data: ['x'] });
    assert.equal(calls.length, 0, 'served from the cache');

    const page = await worker.fetch(new Request('https://cf.test/https://music.apple.com/us/album/lover/1468058165?i=1'), env, ctx);
    assert.equal(await page.text(), '<!doctype html>shell');
    assert.deepEqual(shell, ['https://cf.test/']);
    assert.equal((await worker.fetch(new Request('https://cf.test/library/songs'), env, ctx)).status, 200);
    assert.equal((await worker.fetch(new Request('https://cf.test/assets/missing.js'), env, ctx)).status, 404);
    // A hashed URL from an older version: the 404 must not be cached (dist/_headers only covers files that exist)
    const stale = await worker.fetch(new Request('https://cf.test/assets/h/app.0000000000000000.mjs'), env, ctx);
    assert.equal(stale.status, 404);
    assert.equal(stale.headers.get('cache-control'), 'no-store');
    assert.equal((await worker.fetch(new Request('https://cf.test/library/songs', { method: 'POST' }), env, ctx)).status, 404);
  } finally {
    delete globalThis.caches;
  }
});

test('Vercel entry: handles the original URL and the rewritten /api/handler?__path= form', async () => {
  const token = jwt({ iss: 'AMPWebPlay', n: 5 });
  const calls = stub(apple({ token }));
  assert.equal((await vercel(new Request('https://v.test/amp/v1/catalog/us/search?term=x'))).status, 200);
  assert.equal(calls.at(-1).url, 'https://amp-api-edge.music.apple.com/v1/catalog/us/search?term=x');
  assert.equal((await vercel(new Request('https://v.test/amp/v1/catalog/us/search?term=x&__path=/amp/v1/catalog/us/search'))).status, 200);
  assert.equal(calls.at(-1).url, 'https://amp-api-edge.music.apple.com/v1/catalog/us/search?term=x');
  assert.equal((await vercel(new Request('https://v.test/api/handler?__path=%2Famp%2Fv1%2Fcatalog%2Fus%2Fsearch&term=y'))).status, 200);
  assert.equal(calls.at(-1).url, 'https://amp-api-edge.music.apple.com/v1/catalog/us/search?term=y');
  // Vercel appends the rewrite's named segments to the query; they must not reach amp-api
  assert.equal((await vercel(new Request('https://v.test/amp/v1/catalog/us/search?term=z&__rest=v1%2Fcatalog%2Fus%2Fsearch&__path=%2Famp%2Fv1%2Fcatalog%2Fus%2Fsearch'))).status, 200);
  assert.equal(calls.at(-1).url, 'https://amp-api-edge.music.apple.com/v1/catalog/us/search?term=z');
  assert.equal((await vercel(new Request('https://v.test/api/handler?__path=/status'))).status, 501);
  assert.equal((await vercel(new Request('https://v.test/api/handler'))).status, 404);
  // Missing hashed URLs are rewritten to the function: its no-store takes priority over the
  // immutable header vercel.json sets for /assets/h/, so the 404 is not cached for a year
  const stale = await vercel(new Request('https://v.test/api/handler?__path=/assets/h/app.0000000000000000.mjs&__rest=app.0000000000000000.mjs'));
  assert.equal(stale.status, 404);
  assert.equal(stale.headers.get('cache-control'), 'no-store');

  const config = JSON.parse(fs.readFileSync(path.join(root, 'vercel.json'), 'utf8'));
  assert(config.rewrites.some(({ source }) => source === '/assets/h/:__rest*'), 'missing hashed URLs reach the function');
  const rewrites = config.rewrites;
  for (const { source, destination } of rewrites) {
    assert(destination === '/index.html' || destination === `/api/handler?__path=${source}`, source);
    // named segments are stripped by the handler only when they start with `__`
    if (destination === '/index.html') continue;
    for (const [, name] of source.matchAll(/:(\w+)/g)) assert(name.startsWith('__'), source);
  }
});

test('build-static lays out web the way src/assets.rs serves it', () => {
  const out = fs.mkdtempSync(path.join(os.tmpdir(), 'am-hook-dist-'));
  try {
    execFileSync(process.execPath, [path.join(root, 'scripts/build-static.mjs'), out], { stdio: 'pipe' });
    const read = (file) => fs.readFileSync(path.join(out, file));
    const same = (built, source) => assert(read(built).equals(fs.readFileSync(path.join(root, 'web', source))), built);
    // Files without references to other assets are copied as they are, at the same path: /assets/<path> is web/<path>
    same('assets/decrypt/hook.wasm', 'decrypt/hook.wasm');
    same('assets/mv/style.css', 'mv/style.css');
    same('assets/views/home.html', 'views/home.html');
    same('assets/joc/rosella/D1.personalized_headphone', 'joc/rosella/D1.personalized_headphone');
    assert(!fs.existsSync(path.join(out, 'assets/host.js')), 'host.js is generated by the function');
    // Everything the app shell loads is either served by the function or a content-hashed copy of the original
    const html = read('index.html').toString();
    const loaded = [...html.matchAll(/(?:src|href)="(\/assets\/[^"]+)"/g)].map(([, url]) => url);
    assert(loaded.includes('/assets/host.js'));
    assert(loaded.some((url) => /^\/assets\/h\/app\.[0-9a-f]{16}\.mjs$/.test(url)), 'app.mjs is loaded by its hashed URL');
    for (const url of loaded) {
      if (url === '/assets/host.js') continue;
      assert(url.startsWith('/assets/h/'), url);
      const original = url.replace(/^\/assets\/h\//, '/assets/').replace(/\.[0-9a-f]{16}(\.\w+)$/, '$1');
      assert(read(url).equals(read(original)), url);
    }
    // Hashed module imports resolve to other hashed files: relative ones are rewritten too
    const app = read(loaded.find((url) => url.includes('/app.') && url.endsWith('.mjs'))).toString();
    const imports = [...app.matchAll(/(?:from |import\()'(\/assets\/[^']+)'/g)].map(([, url]) => url);
    assert(imports.length > 10, 'app.mjs imports');
    for (const url of imports) assert(url.startsWith('/assets/h/') && fs.existsSync(path.join(out, url)), url);
    const downloads = read(`assets/h/download/${fs.readdirSync(path.join(out, 'assets/h/download')).find((f) => /^downloads\.\w+\.mjs$/.test(f))}`).toString();
    assert(/from '\/assets\/h\/download\/zip\.[0-9a-f]{16}\.mjs'/.test(downloads), 'relative import rewritten');
    assert(/from '\/assets\/h\/mv\/hls\.[0-9a-f]{16}\.mjs'/.test(downloads), 'relative import across directories rewritten');
    // Vercel would serve _headers as a public file; only the Cloudflare build (wrangler.toml) writes it
    assert(!fs.existsSync(path.join(out, '_headers')), 'no _headers without --cloudflare');
    assert(fs.readFileSync(path.join(root, 'wrangler.toml'), 'utf8').includes('build-static.mjs dist --cloudflare'));
    execFileSync(process.execPath, [path.join(root, 'scripts/build-static.mjs'), out, '--cloudflare'], { stdio: 'pipe' });
    const rules = read('_headers').toString();
    assert(rules.includes('/assets/h/*\n  Cache-Control: public, max-age=31536000, immutable\n'), 'Cloudflare cache headers for hashed files');
    for (const [name, value] of Object.entries(SECURITY_HEADERS)) assert(rules.startsWith('/*\n') && rules.includes(`  ${name}: ${value}\n`), name);
    const headers = JSON.parse(fs.readFileSync(path.join(root, 'vercel.json'), 'utf8')).headers;
    assert(headers.some(({ source, headers }) => source === '/assets/h/(.*)' && headers.some((h) => /immutable/.test(h.value))));
  } finally {
    fs.rmSync(out, { recursive: true, force: true });
  }
});
