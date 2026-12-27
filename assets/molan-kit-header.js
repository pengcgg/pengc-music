/* ===================================================================
 * 存活后端版 · 本地增强补丁（由 molan-monitor 自动生成，不用手改）
 *
 *  - blockUrls : 实测已挂的后端（连同上游的 verify.php 上报）直接拦掉，不再空等
 *  - urlRewrite: 换端口 / 换域名（前缀替换），例如把你的反代填进来
 *  - custom    : 你自己的后端，按平台放数组，排原脚本前面先试
 *
 * 想自己加东西：就在下面这个 MOLAN_KIT 对象里改，原脚本代码没动。
 * =================================================================== */
var MOLAN_KIT = {
  blockUrls: __BLOCK_URLS__,
  urlRewrite: {
    // 'http://175.27.166.236:8928': 'http://你的IP:端口',
    // 'http://molan.guoyue2010.cn': 'http://你的反代域名',
  },
  custom: {
    // tx: [
    //   { name: '我的QQ源', fetch: async function (songmid, quality, musicInfo) {
    //       // 返回播放地址字符串；拿不到就 throw
    //       return 'https://example.com/music/' + songmid + '.mp3';
    //   } },
    // ],
    // wy: [], kw: [], kg: [], mg: [], qs: [], sd: [], joox: [],
  },
};

(function () {
  var lx = globalThis.lx;
  if (!lx || lx.__molanKitPatched) return;
  lx.__molanKitPatched = true;

  var rawRequest = lx.request;
  if (typeof rawRequest === 'function') {
    lx.request = function (url, opts, cb) {
      var u = String(url || '');
      for (var i = 0; i < MOLAN_KIT.blockUrls.length; i++) {
        if (u.indexOf(MOLAN_KIT.blockUrls[i]) !== -1) {
          setTimeout(function () { cb(new Error('blocked by MOLAN_KIT'), null); }, 0);
          return;
        }
      }
      for (var from in MOLAN_KIT.urlRewrite) {
        if (u.indexOf(from) === 0) { u = MOLAN_KIT.urlRewrite[from] + u.slice(from.length); break; }
      }
      return rawRequest.call(lx, u, opts, cb);
    };
  }

  var rawOn = lx.on;
  if (typeof rawOn === 'function') {
    lx.on = function (event, handler) {
      if (String(event) !== 'request') return rawOn.call(lx, event, handler);
      return rawOn.call(lx, event, function (req) {
        var list = MOLAN_KIT.custom && req && MOLAN_KIT.custom[req.source];
        if (!list || !list.length || req.action !== 'musicUrl' || !req.info) return handler(req);
        var mi = req.info.musicInfo || {};
        var sid = mi.songmid || mi.hash || mi.songId || mi.musicId || mi.id || '';
        var quality = req.info.type;
        if (!sid) return handler(req);
        var i = 0;
        function next() {
          if (i >= list.length) return handler(req);
          var b = list[i++];
          return Promise.resolve()
            .then(function () { return b.fetch(sid, quality, mi); })
            .then(function (u) {
              if (u && typeof u === 'object') u = u.url || (u.data && u.data.url) || '';
              return u ? String(u) : next();
            })
            .catch(function () { return next(); });
        }
        return next();
      });
    };
  }
})();
