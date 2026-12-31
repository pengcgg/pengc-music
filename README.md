# 墨澜音乐源 · 后端存活监测

自动盯着上游 [baiji6/molanyinyueyuan](https://github.com/baiji6/molanyinyueyuan) 的最新音源脚本，
把里面每个平台、每个后端接口挨个实测一遍：

- 哪些接口还活着、多少毫秒出链
- 哪些接口挂了、挂的原因（报错原文）
- 哪些可能是海外出口被地区限制（国内能用的）

然后生成两样东西：

1. **`docs/status.json`** —— 完整探测结果（机器可读）
2. **`dist/墨澜_vX.Y.Z_存活版.js`** —— 把已挂掉的后端写进 `blockUrls` 拦截掉、其它一行没动的可导入音源
   （上游的 `verify.php` 指纹上报也一并拦了）

GitHub Actions 每 6 小时自动跑一遍，结果直接提交回仓库。

---

## 直接拿去用

1. 打开 `dist/` 里最新那份 `墨澜_vX.Y.Z_存活版.js`
2. 全文复制
3. 打开 LX Music → 设置 → 音源管理 → 自定义音源 → 粘贴 → 保存

原脚本代码一行没改，只在最上面加了一层 `MOLAN_KIT` 配置：

- `blockUrls`：已挂后端的域名/路径，遇到直接丢，不用再干等超时
- `urlRewrite`：换端口 / 换反代（例 `'http://175.27.166.236:8928': 'http://你的IP:8928'`）
- `custom`：加你自己的源，排原后端前面先试

> 注意：测试曲 ID 填在 `config/config.json`。如果某个平台整平台 0 存活，脚本会认为
> 「可能测试曲失效」，**不会**屏蔽该平台任何后端，免得误伤。

---

## 当前状态

<!--STATUS:START-->
> 上次自动检测：2026-12-31T14:17:23+08:00 ｜ 上游：墨澜音乐源 v2.4.0（`aeeedc2`）
> 后端存活：**3 / 18**

| 平台 | 测试曲 | 可用 | 后端实测 |
|---|---|---|---|
| QQ音乐 (tx) | `0039MnYb0qxYhV` | 3/8 | 可用 QMCv2 QQ（739ms）<br>跳过 落月v2（无外部请求）<br>可用 落月v3（3852ms）<br>跳过 落月v2·全景声降级（无外部请求）<br>跳过 落月v3·全景声降级（无外部请求）<br>挂了 云记QQ(海堂)（https://musicserver.haitangw.cc/v1/ -> 客户端授权校验失败，请重新打开 App 后…）<br>可用 baimusic QQ（483ms）<br>挂了 落月v2·试听兜底（请求超时 12000ms） |
| 网易云音乐 (wy) | `1426233208` | 0/1 | 挂了 ikun网易云（ikun网易云: 未知错误）<br>**本平台 0 存活：可能测试曲 ID 失效，未屏蔽任何后端** |
| 酷我音乐 (kw) | `80081791` | 0/3 | 疑似地区限制 酷我主接口（酷我主接口: This resource is not available in your region or coun…）<br>跳过 HelloWorld KW 主API（无外部请求）<br>挂了 HelloWorld KW 备用API（HelloWorld KW 备用API: 未知错误）<br>**本平台 0 存活：可能测试曲 ID 失效，未屏蔽任何后端** |
| 酷狗音乐 (kg) | `337D5E77AA94AEFC88BD1D67544FA0B9` | 0/3 | 挂了 海堂KG（海堂KG: 无数据）<br>挂了 白姬KG（白姬KG: 无数据）<br>挂了 星海KG（星海KG: 统一上游请求失败：Get "http://183.66.27.22:48006/index.php?sour…）<br>**本平台 0 存活：可能测试曲 ID 失效，未屏蔽任何后端** |
| 咪咕音乐 (mg) | `60084600081` | 0/3 | 挂了 咪咕官方v2.4（官方v2.4 PQ: 歌曲下线暂不支持播放，敬请期待）<br>挂了 星海咪咕（星海咪咕: 统一上游请求失败：Get "http://183.66.27.22:48006/index.php?sour…）<br>挂了 云记咪咕(海堂)（https://musicserver.haitangw.cc/v1/ -> 客户端授权校验失败，请重新打开 App 后…）<br>**本平台 0 存活：可能测试曲 ID 失效，未屏蔽任何后端** |
| 汽水音乐 (qs) | （未配置） | 0/0 | 未配置测试曲，跳过（在 `config/config.json` 里填上就行） |
| 汽水音乐(sd) (sd) | （未配置） | 0/0 | 未配置测试曲，跳过（在 `config/config.json` 里填上就行） |
| JOOX音乐 (joox) | （未配置） | 0/0 | 未配置测试曲，跳过（在 `config/config.json` 里填上就行） |
<!--STATUS:END-->

---

## 自己跑

需要 Rust + Node（探测脚本要在沙箱里加载 JS 音源，Node 是必须的运行时）。

```bash
# 拉上游最新脚本、全量测一遍、生成报告和存活版
cargo run --release -- probe

# 不想拉上游，直接测本地某个版本
cargo run --release -- probe --local /path/to/墨澜音乐源v2.4.0.js

# 换配置 / 探针路径
cargo run --release -- probe --config config/config.json --harness harness/probe.js
```

产物：`docs/status.json`、`dist/墨澜_vX.Y.Z_存活版.js`、`README.md` 的状态表。

### 怎么测的

1. **发现后端**：先把所有网络请求都拦掉跑一次，脚本会按顺序打印「尝试后端: 名字」并依次失败，
   这时的请求记录能对上每个后端请求了哪些域名 —— 上游加了新后端也能自动认出来。
2. **单后端隔离测**：一次只放行这一个后端自己的域名，其它请求立刻失败，
   相当于逼着脚本只走这一个后端。返回了播放链接 = 活；否则记下失败原因。
3. **多测一轮**：失败原因命中 `regionHints`（地区 / 版权 / 407 之类）的会再测一次，并在表里标「疑似地区限制」。

### 配置（`config/config.json`）

| 字段 | 说明 |
|---|---|
| `upstream.repo` | 上游仓库地址 |
| `quality` | 探测用音质，默认 `128k` |
| `requestTimeoutMs` / `overallTimeoutMs` | 单请求超时 / 单次完整调用超时 |
| `retries` | 失败重试次数（重试次数 = retries + 1） |
| `concurrency` | 同时测几个后端 |
| `regionHints` | 判断「可能地区限制」的关键词 |
| `platforms[].testSong.id` | 该平台测试曲 ID（空着 = 跳过该平台） |
| `platforms[].testSong.musicInfo` | 需要额外字段的平台（酷狗 `hash`、咪咕 `copyrightId` 等） |

**默认测试曲**：QQ `0039MnYb0qxYhV`、网易云 `1426233208`、酷我 `80081791`、酷狗 `337D5E77…`、咪咕 `60084600081`；
汽水 / JOOX 还没填有效 ID，填上就会自动开始测。

---

## 局限（先说清楚，免得误判）

- **出口 IP 影响**：GitHub Actions 是海外 IP，酷我主接口、网易云这类对地区敏感的接口会被判死。
  表里标「疑似地区限制」的，建议在自己电脑上 `--local` 再测一遍。
- **测试曲失效**：某首歌下架 / 变 VIP 会让整平台看起来全挂。看到整平台 0 存活先换测试曲再跑。
- **只测「能不能出链」**：不验证播放地址能不能真的拉下音频（有些接口出链了但地区限制拉不到流）。
- **探测不收集 Cookie**：脚本里 Cookie 为空，测的是不带 Cookie 时的可用性；填了 Cookie 能解锁的音质档位不在测试范围。
