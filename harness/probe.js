#!/usr/bin/env node
'use strict';
/*
 * probe.js —— 在沙箱里加载 LX Music 音源脚本，跑一次 musicUrl，把过程写成 JSON。
 *
 * 只做一件事：给一个脚本 + 一个平台 + 一个歌曲 ID，返回
 *   { ok, url, err, ms, logs, requests, inited }
 * 可选：--allow host1,host2 只放行这些域名的请求，其它请求立刻失败（用来逐个后端隔离测）
 *       --block-all        所有请求立刻失败（用来发现后端清单和每个后端的域名）
 *       --verify           只加载，检查 inited（检查生成的 js 能不能被 LX 加载）
 */

const fs = require('fs');
const vm = require('vm');
const http = require('http');
const https = require('https');
const zlib = require('zlib');
const crypto = require('crypto');

function parseArgs(argv) {
  const out = { _: [] };
  for (let i = 0; i < argv.length; i++) {
    const a = argv[i];
    if (a.startsWith('--')) {
      const k = a.slice(2);
      const v = argv[i + 1] && !argv[i + 1].startsWith('--') ? argv[++i] : '1';
      out[k] = v;
    } else out._.push(a);
  }
  return out;
}

const args = parseArgs(process.argv.slice(2));
if (!args.script) {
  console.error('usage: probe.js --script <file> --platform <key> --id <songid> [--allow a,b] [--block-all] [--verify]');
  process.exit(2);
}

const ALLOW = args.allow ? String(args.allow).split(',').map((s) => s.trim().toLowerCase()).filter(Boolean) : null;
const BLOCK_ALL = !!args['block-all'];
const VERIFY = !!args.verify;
const REQ_TIMEOUT = Number(args.timeout || 12000);
const OVERALL_TIMEOUT = Number(args.overall || 60000);

const logs = [];
const requests = [];
let t0 = Date.now();
const el = () => Date.now() - t0;

function hostOf(u) {
  try {
    return new URL(u).host.toLowerCase();
  } catch (e) {
    return '';
  }
}
function pathOf(u) {
  try {
    const x = new URL(u);
    return x.pathname;
  } catch (e) {
    return '';
  }
}

function rawRequest(u, opts, cb) {
  if (typeof cb !== 'function') cb = () => {};
  const url = String(u || '');
  const host = hostOf(url);
  const path = pathOf(url);

  // 永远拦掉上游的指纹上报接口，探测过程不替它上报
  if (/verify\.php/i.test(url)) {
    requests.push({ t: el(), url, host, path, blocked: 'verify' });
    return setTimeout(() => cb(new Error('blocked: verify.php'), null), 1);
  }
  if (BLOCK_ALL || (ALLOW && !ALLOW.includes(host))) {
    requests.push({ t: el(), url, host, path, blocked: true });
    return setTimeout(() => cb(new Error('blocked: probe'), null), 1);
  }

  const started = Date.now();
  let uo;
  try {
    uo = new URL(url);
  } catch (e) {
    return cb(new Error('bad url'), null);
  }
  const lib = uo.protocol === 'https:' ? https : http;
  const o = opts || {};
  let headers = Object.assign({}, o.headers || {});
  let body = o.body;
  if (body !== undefined && body !== null && typeof body === 'object' && !Buffer.isBuffer(body)) {
    if (!headers['Content-Type'] && !headers['content-type']) headers['Content-Type'] = 'application/json';
    body = JSON.stringify(body);
  }
  if (typeof body === 'string') body = Buffer.from(body);
  if (body && !headers['Content-Length'] && !headers['content-length']) headers['Content-Length'] = body.length;

  const rec = { t: el(), url, host, path };
  requests.push(rec);

  let done = false;
  const finish = (err, res) => {
    if (done) return;
    done = true;
    rec.ms = Date.now() - started;
    if (err) {
      rec.err = String((err && err.message) || err).slice(0, 200);
      cb(err, null);
    } else {
      rec.status = res.statusCode;
      cb(null, res);
    }
  };

  let req;
  try {
    req = lib.request(uo, { method: (o.method || 'GET').toUpperCase(), headers, timeout: Number(o.timeout) || REQ_TIMEOUT }, (res) => {
      const chunks = [];
      res.on('data', (c) => chunks.push(c));
      res.on('end', () => {
        finish(null, {
          statusCode: res.statusCode,
          headers: res.headers,
          body: Buffer.concat(chunks).toString('utf8'),
        });
      });
    });
  } catch (e) {
    return finish(e);
  }
  req.on('timeout', () => {
    try { req.destroy(); } catch (e) {}
    finish(new Error('timeout'), null);
  });
  req.on('error', (e) => finish(e, null));
  if (body) req.write(body);
  req.end();
}

function sandbox(scriptPath, raw) {
  const st = { handler: null, inited: null };
  const lx = {
    EVENT_NAMES: { request: 'request', inited: 'inited', updateInfo: 'updateInfo' },
    version: '2.0.0',
    apiVersion: '2.0.0',
    env: 'desktop',
    currentScriptInfo: { name: 'molan-probe', description: '', version: '1', author: '', homepage: '', type: 'lx', rawScript: raw },
    request: rawRequest,
    on(event, fn) {
      if (String(event) === 'request') st.handler = fn;
    },
    send(event, data) {
      if (String(event) === 'inited') st.inited = data;
    },
    utils: {
      crypto: {
        md5: (s) => crypto.createHash('md5').update(String(s)).digest('hex'),
        randomBytes: (n) => crypto.randomBytes(n),
        aesEncrypt: (buf, mode, key, iv) => {
          const c = crypto.createCipheriv(mode, key, iv || null);
          return Buffer.concat([c.update(Buffer.from(buf)), c.final()]);
        },
        aesDecrypt: (buf, mode, key, iv) => {
          const d = crypto.createDecipheriv(mode, key, iv || null);
          return Buffer.concat([d.update(Buffer.from(buf)), d.final()]);
        },
        rsaEncrypt: (buf, key) => crypto.publicEncrypt(key, Buffer.from(buf)),
      },
      buffer: {
        from: (b) => Buffer.from(b),
        bufToString: (b, enc) => Buffer.from(b).toString(enc || 'utf8'),
      },
      zlib: {
        inflate: (b) => zlib.inflateSync(Buffer.from(b)),
        deflate: (b) => zlib.deflateSync(Buffer.from(b)),
      },
    },
  };
  const ctx = {
    console: {
      log: (...a) => logs.push({ t: el(), text: a.map((x) => String(x)).join(' ') }),
      error: (...a) => logs.push({ t: el(), text: 'ERR ' + a.map((x) => String(x)).join(' ') }),
      warn: (...a) => logs.push({ t: el(), text: 'WARN ' + a.map((x) => String(x)).join(' ') }),
    },
    Buffer, setTimeout, clearTimeout, setInterval, clearInterval,
    TextEncoder, TextDecoder, URL, URLSearchParams,
    AbortController, AbortSignal,
  };
  ctx.globalThis = ctx;
  ctx.window = ctx;
  ctx.lx = lx;
  vm.createContext(ctx);
  vm.runInContext(raw, ctx, { timeout: 30000, filename: scriptPath });
  return st;
}

function finish(obj) {
  process.stdout.write(JSON.stringify(obj) + '\n');
  process.exit(0);
}

(async () => {
  let raw;
  try {
    raw = fs.readFileSync(args.script, 'utf8');
  } catch (e) {
    return finish({ ok: false, err: 'read script: ' + e.message, logs: [], requests: [] });
  }

  let st;
  t0 = Date.now();
  try {
    st = sandbox(args.script, raw);
  } catch (e) {
    return finish({ ok: false, err: 'load: ' + String((e && e.message) || e).slice(0, 300), logs, requests });
  }

  if (VERIFY) {
    return finish({
      ok: !!st.handler && !!st.inited,
      err: st.handler && st.inited ? null : 'script did not init',
      sources: st.inited && st.inited.sources ? Object.keys(st.inited.sources) : [],
      logs, requests,
    });
  }

  if (!st.handler) return finish({ ok: false, err: 'no request handler', logs, requests });
  if (!st.inited) return finish({ ok: false, err: 'not inited', logs, requests });

  const platform = String(args.platform || 'tx');
  const id = String(args.id || '');
  if (!id) return finish({ ok: false, err: 'need --id', logs, requests });

  let extra = {};
  if (args['music-info']) {
    try { extra = JSON.parse(args['music-info']); } catch (e) {}
  }
  const musicInfo = Object.assign(
    {
      songmid: id, hash: id, songId: id, musicId: id, rid: id, id,
      copyrightId: id, strMediaMid: id, albumMid: '', albumId: '',
      name: '', singer: '', albumName: '', interval: '03:30',
    },
    extra
  );
  const quality = String(args.quality || '128k');

  logs.length = 0;
  requests.length = 0;

  const guard = setTimeout(() => {
    finish({ ok: false, err: 'overall timeout', ms: OVERALL_TIMEOUT, logs, requests });
  }, OVERALL_TIMEOUT);
  guard.unref && guard.unref();

  const started = Date.now();
  let result = null;
  let err = null;
  try {
    result = await Promise.race([
      Promise.resolve(st.handler({ source: platform, action: 'musicUrl', info: { type: quality, musicInfo } })),
      new Promise((_, rej) => setTimeout(() => rej(new Error('call timeout')), OVERALL_TIMEOUT - 2000)),
    ]);
  } catch (e) {
    err = String((e && e.message) || e).slice(0, 300);
  }

  let url = result;
  if (url && typeof url === 'object') url = url.url || (url.data && url.data.url) || '';
  url = url ? String(url) : '';

  finish({
    ok: !!url && !err,
    url: url || null,
    err: err,
    ms: Date.now() - started,
    logs,
    requests,
  });
})();
