# 客户端与服务器支持 4K@60fps 的可行性分析

- 分析对象：`rustdesk-app`（客户端/受控端，`feat/udp-punch`，HEAD `03bb861df`）+ `rustdesk-liusir`（服务端，`feat/udp-punch`，HEAD `9dd151b`）
- 依赖源码口径：`hwcodec ec38eba`、`kcp-sys 938eda3`、`async-speed-limit f89f702a`（均取自 `~/.cargo/git/checkouts/`，与 `Cargo.lock` 一致）
- 本文为**只读可行性分析**，不含代码改动。所有结论均附 `文件:行`；标「推断」的为基于实测常量的算术推导，非实机测量。

---

## 1. 结论摘要

**分三层回答：硬件能，传输能，但这套代码不能——瓶颈是四个写死的常量加一个不含 fps 项的码率公式，不是算力也不是带宽。**

| 层 | 4K60 可行性 | 一句话 |
|---|---|---|
| 硬件/驱动 | ✅ 普遍具备 | 2019 年后的 NVENC/QSV/AMF、Apple Silicon、多数 VAAPI GPU 都支持 4K60 编码 |
| 采集 | ⚠️ 需改造 | 三平台都能拿到 60fps 的源，但每帧要做 2–3 次 33 MB 全帧搬运，4K60 合计约 6 GB/s 内存流量 |
| 编码 | ❌ 结构性不可达 | 码率公式**没有 fps 形参**，4K 默认只分到 **4.78 Mbps**（目标需 20–40 Mbps）；`DEFAULT_FPS=30` 写死且运行期无 setter |
| 传输（直连） | ✅ 带宽够 | KCP 窗口 1.2 MB，50 ms RTT 下理论 193 Mbps；TCP 无限速 |
| 传输（中继） | ❌ 物理不可行 | hbbr 单会话硬顶 **16.78 Mbps**，30 分钟后可能降到 4.19 Mbps |
| 解码/渲染 | ⚠️ 需改造 | 解码无 4K 限制；但 macOS 默认软渲染每帧 31 MB，Windows 才有零拷贝 |
| 帧率链路 | ❌ 结构性不可达 | 服务端 `spf` 节流 + QoS 逐秒爬升（翻倍路径约 4 秒但极易永久失效，之后需约 24 秒，任何一次 >50 ms 延迟即归零）+ 客户端 `fps_control` 反向砍半且不可逆 |

**一句话结论：4K 分辨率本身没有任何硬性拦截（编码器不会拒绝 4K），但当前实现会把 4K 压在 30fps、约 4.8 Mbps 下输出——画面细节和运动流畅度都远达不到 4K60 应有的水平。走中继则连 4K30 的高码率都过不去。**

---

## 2. 端到端预算对账（先看数字，再看代码）

### 2.1 4K60 到底需要多少带宽

屏幕内容（非摄像头）4K60 的经验值：**20–40 Mbps**（H.264/HEVC，文字为主可偏低，视频/游戏偏高）。业界公开基准：Google 对 3840×2160@50/60 直播推荐 VP9 **25.2 Mbps**；YouTube 4K60 ingest 要求 H.264 **50 Mbps**、HEVC/AV1 **35 Mbps**。

### 2.2 当前实际能给出多少

| 画质档 | ratio | base (kbps) | factor | 4K 实际码率 |
|---|---|---|---|---|
| Low | 0.5 | 2500 | 1.333 | **4.17 Mbps** |
| Balanced（默认） | 0.67 | 3350 | 1.426 | **4.78 Mbps** |
| Best | 1.5 | 7500 | 1.154 | **8.65 Mbps** |
| 要 20 Mbps | ≈4.0 | 20000 | 1.053 | 21.1 Mbps |
| 要 40 Mbps | ≈7.8 | 39000 | 1.026 | 40.0 Mbps |

计算依据：`libs/scrap/src/common/codec.rs:946` 的 4K 预设 `(3840, 2160, 5000)`；`libs/scrap/src/common/hwcodec.rs:258-282` 的 `factor = 1 + 1/(1+(base-2000)*0.001)`（H.264，非 Android）。

**缺口：默认档约 1/4 到 1/8。** 即使客户端把画质滑块拉到 Best，也只有 8.65 Mbps。

### 2.3 一个被埋掉的系统性偏差

把 4K 和 1080p 放在一起看：

```
1080p: base = 2073×0.67 = 1389  < 2000 → factor = 2.0   → 2778 kbps
4K:    base = 5000×0.67 = 3350  > 2000 → factor = 1.43  → 4776 kbps
```

4K 的像素是 1080p 的 **4.0 倍**，码率只给了 **1.72 倍**——**每像素比特数掉到 43%**。

`factor` 的设计本意是「低码率时给 H.264 一点补偿」（`base < 2000` 时翻倍），但它随 `base` 增大单调趋近 1.0，于是形成一个没有明说的倾向：**分辨率越高，单位像素的码率预算越紧**。这不是 bug，是公式形状的必然结果，但它是 4K 画质变差的第一个原因，而且不看这段代码完全看不出来。

---

## 3. 失败链顺序（4K60 实际跑起来会怎样）

不是「传不动」，而是五道闸门依次关上：

1. **编码器只产出 ~4.8 Mbps**（`codec.rs:946` + `hwcodec.rs:258`）→ 画面先糊。用户体感是「4K 了但看不清」。
2. **用户手动拉高画质到 20 Mbps** 后，若走中继 → **hbbr 单会话 16.78 Mbps 令牌桶**（`relay_server.rs:44`）成为第二道墙，且令牌桶**不丢包、只阻塞**（`async-speed-limit` 的 `consume` 返回需 sleep 的时长），于是延迟上涨而非画质下降。
3. **延迟上涨喂给 QoS**：`TestDelay` 测的是自身排队时延（`video_qos.rs:43-52` 的注释明说「measures the queue in front of it rather than the path RTT」），`avg_delay >= 150` ms 即按 `dividend_ms/avg_delay` 或 `fps/(avg_delay/150)` 除 fps（`video_qos.rs:521-537`）。
4. **发送队列里 >1000 ms 的非关键帧被丢**（`connection.rs:512` 的 `STALE_VIDEO_FRAME_MS`），每丢一帧请求一次关键帧（限 1 次/秒，`connection.rs:4650`）→ 而**所有硬件编码器的 `force_keyframe` 是空实现**（`codec.rs:80`）→ 请求被静默丢弃 → 慢客户端只能等编码器重建（`bail!("SWITCH")`）才恢复。这比「关键帧更大」更糟：**它根本不来**。
5. **客户端解码跟不上则反向命令降帧**：`auto_fps = limited_fps / 2`（`io_loop.rs:1618-1636`），发给受控端作为新的 `custom_fps`，且用户无法分辨这是自动的还是自己设的。

---

## 4. 逐层事实

### 4.1 采集层

**三平台都能拿到 60fps 的源，但代价是三份 4K 帧缓冲。**

单帧 4K BGRA = 3840×2160×4 = **31.6 MB**；60fps = **1.99 GB/s** 单次搬运。

| 平台 | 路径 | 4K60 内存流量（推断） | 关键证据 |
|---|---|---|---|
| Windows | DXGI Desktop Duplication | `CopyResource`(33MB) + `would_block_if_equal`(33MB) + libyuv I420(33MB) ≈ **6.0 GB/s** | `libs/scrap/src/dxgi/mod.rs:508`、`libs/scrap/src/common/mod.rs:124`、`libs/scrap/src/common/convert.rs:73` |
| macOS | CGDisplayStream | `surface_to_bgra`(33MB) + `would_block_if_equal`(33MB) ≈ **4.0 GB/s** | `libs/scrap/src/quartz/frame.rs:41-51`、`libs/scrap/src/common/quartz.rs:56` |
| Linux X11 | XCB SHM | 同步全屏 33MB + memcmp(33MB) ≈ **4.0 GB/s**，且同步阻塞 | `libs/scrap/src/x11/capturer.rs:78-100` |
| Linux Wayland | PipeWire | `always-copy=true` + `videoconvert` + `drop=true`，GStreamer 内部另有拷贝 | `libs/scrap/src/wayland/pipewire.rs:298,306,309` |
| Linux DRM | 直采 | 唯一**为高刷设计**的通道 | `src/server/drm_capturer.rs:152-166` |

**采集层没有 60fps 上限。** 三个平台都不设帧率钳制：

- DXGI：`AcquireNextFrame(timeout)` 的 timeout 直接等于 `spf`（`libs/scrap/src/common/dxgi.rs:44-48`），代码里没有任何 fps 常量。
- macOS：`throttle: 0.0`（`libs/scrap/src/quartz/config.rs:67-73`）→ `kCGDisplayStreamMinimumFrameTime = 0`，即不限帧率。
- X11/Wayland：`_timeout` 被直接丢弃（`libs/scrap/src/common/x11.rs:23`）。

**两个隐患值得单列：**

1. **macOS 没有用 ScreenCaptureKit。** 全仓 grep `ScreenCaptureKit|SCStream|SCShareableContent` 只命中音频（`src/server/audio_service.rs:189,217`），视频采集仍是 2014 年的 `CGDisplayStream`。这条老 API 在 Apple Silicon 上的 4K60 表现是本方案最大的不确定项，**无法从代码判定，必须实测**。

2. **Retina 下「4K 逻辑分辨率」会被放大成 8K 采集。** `scale()` 在 `ENABLE_RETINA` 开启时返回 `BackingScaleFactor`（`libs/scrap/src/quartz/display.rs:73-84`，默认开，`libs/scrap/src/quartz/mod.rs:16`），`width()` 返回 `CGDisplayPixelsWide × scale`（`:36-44`）。

   分两种情形：
   - **4K 物理屏**（3840×2160，逻辑模式通常是 1920×1080、scale 2）：`1920×2 = 3840` → 采集正好是 4K，**没问题**。
   - **5K/6K 屏把逻辑分辨率设成 3840×2160**（scale 2）：`3840×2 = 7680` → 按 **7680×4320** 采集，单帧 126 MB，60fps 即 7.6 GB/s。

   也就是说 Retina 的问题不是「所有 4K 都变 8K」，而是**在高分屏上选「4K 分辨率」会得到 8K 的数据量**。这恰恰是「我要 4K60」时最可能被选中的配置，所以需要在验证阶段先确认目标机器的实际 `width()`（§8 第 3 项）。

**等值帧丢弃是 4K 下的隐藏成本：**

`libs/scrap/src/common/mod.rs:122-129`：

```rust
pub fn would_block_if_equal(old: &mut Vec<u8>, b: &[u8]) -> std::io::Result<()> {
    if b == &old[..] {
        return Err(io::ErrorKind::WouldBlock.into());
    }
    old.copy_from_slice(b);
    Ok(())
}
```

每帧一次**整帧 memcmp + 整帧 memcpy**。1080p 下是 8 MB/帧（可接受），4K 下是 33 MB/帧（×2）。而且它只在**内容完全相同**时省掉后续步骤——桌面静止时才有用，正是 4K60 视频播放等最需要性能的场景下它完全不起作用。

**虚拟显示器只能 60Hz，且切换分辨率时不带刷新率：**

- `src/virtual_display_manager.rs:204-208`、`:267-271`、`:353-359` 的 `MonitorMode { width, height, sync: 60 }` 全部写死 60。
- `libs/virtual_display/src/lib.rs:10-16` 的结构体本身有 `sync: DWORD` 字段，但调用方从不传 60 以外的值。
- 三平台改分辨率都不设置刷新率：
  - Windows `src/platform/windows.rs:3131-3152`：`dm.dmFields = DM_PELSHEIGHT | DM_PELSWIDTH;`（**不设 `DM_DISPLAYFREQUENCY`**）
  - Linux `src/platform/linux.rs:2127-2133`：`xrandr --output ... --mode WxH`（**无 `--rate`**）
  - macOS：`MacSetMode(display, w, h, true)`

**→ 即使用虚拟显示器，也拿不到 4K@60Hz 之外的刷新率，且无法通过远端接口切换。**

### 4.2 编码层

**码率公式里没有 fps。**

`libs/scrap/src/common/codec.rs:933-951`：

```rust
pub fn base_bitrate(width: u32, height: u32) -> u32 {
```

签名只有宽高。`hwcodec::calc_bitrate(width, height, ratio, h264)`（`libs/scrap/src/common/hwcodec.rs:258`）同样没有 fps 形参。**同一分辨率下 30fps 与 60fps 分到的码率完全相同**——60fps 意味着每帧比特数腰斩，画质直接掉一半。

**编码器上下文的 fps 写死 30，运行期无 setter。**

`libs/scrap/src/common/hwcodec.rs:32`：`pub const DEFAULT_FPS: i32 = 30;`
`libs/scrap/src/common/hwcodec.rs:83`：`fps: DEFAULT_FPS,`

这个值经 `EncodeContext` 传到 C++ 侧，落到 `ec38eba/cpp/common/util.cpp:44-45`：

```cpp
c->time_base = av_make_q(1, 1000);
c->framerate = av_make_q(fps, 1);
```

VRAM 路径同样是常量：`libs/scrap/src/common/vram.rs:78` `framerate: 30`。

**关键判定：这个 30 不会「拦住」60fps 的帧，但会改变码控的分配方式。** 因为 `time_base` 固定为 `1/1000` 且 pts 由调用方传入真实毫秒（`libs/scrap/src/common/hwcodec.rs:123` `pts: frame.pts`），ffmpeg 的 CBR 码控按**墙钟时间**而非帧数分配预算。所以实际效果是：每秒总比特不变、每帧比特按 60 而非 30 分摊 → **画质进一步减半，而不是帧被丢弃**。真正限制帧率的是下面 4.4 节的 `spf` 节流。

**没有 4K 上限校验，也没有 4K 能力探测。**

- 创建期只挡奇数宽高：`ec38eba/src/ffmpeg_ram/encode.rs:64-67`
- 能力探测用 **720p**：`libs/scrap/src/common/hwcodec.rs:689-699`（`width: 1280, height: 720, kbs: 1000`）
- 全仓（含 hwcodec C++）grep `4096|3840|2160|MAX_WIDTH|MAX_HEIGHT` **无匹配**

→ 4K 不可用**不会被探测出来**，只会在真实 4K 会话里以「创建成功但帧率/质量不达标」暴露。

**各平台实际可用的硬件编码器比预期窄**（`ec38eba/src/ffmpeg_ram/encode.rs:168-286`）：

| 平台 | 可用 | 缺失 |
|---|---|---|
| Windows | h264/hevc 的 qsv、nvenc、amf | **没有任何 `*_mf`（Media Foundation）编码器** |
| Linux | **只有 h264_vaapi** | `hevc_vaapi` 被注释（`:258`，注释写 "poor quality on one of my computer"） |
| macOS | **只有 hevc_videotoolbox** | `h264_videotoolbox` 整段注释（`:272`），`mac.mm:97` 写明 "H.264 encoder support is disabled due to frequent reliability issues" |

**「强制关键帧」在所有硬件后端上是空操作。**

`libs/scrap/src/common/codec.rs:80`：

```rust
fn force_keyframe(&mut self) {}
```

只有 `vpxcodec.rs:256` 和 `aom.rs:282` 覆写了它。`HwRamEncoder` 和 `VRamEncoder` 都没有 → `connection.rs` 每秒请求一次关键帧，在 NVENC/VideoToolbox/VAAPI 上**不生效**。而直播路径本来就没有周期性 IDR（`video_service.rs:1120` `if record { Some(240) } else { None }`，`240` 还是帧数且仅录制时生效），所以慢客户端丢帧后只能等下一次 `bail!("SWITCH")` 重建编码器才恢复。

**这是显式的设计决定，不是遗漏。** trait 上的注释写明：*"Encoders that can only do this by restarting keep the default no-op, so their behaviour is unchanged."* —— 对只能靠重建才能插关键帧的编码器，保持空操作以不改变现有行为。

需要区分两点。注释说的前提「只能靠重启」在 hwcodec 上是**无法证伪的**：该 crate 根本没有暴露插 IDR 的接口（RAM 只有 `set_bitrate`，`ec38eba/src/ffmpeg_ram/encode.rs:144`；VRAM 的 `framerate`/`gop` 仅在构造时传入，`ec38eba/cpp/ffmpeg_vram/ffmpeg_vram_encode.cpp:480-484`），所以「用重启代替」是当前唯一可行的手段，代价是每次重建一个 4K 编码器。**30fps/4.8 Mbps 的会话里丢帧少见、重建代价占比小，这个取舍是合理的；4K60 下同一取舍的成本显著上升，需要重新评估（见 R9）。**

**VP9 软编会静默降级而不是报错。** `vpxcodec.rs:85` `rc_dropframe_thresh = 25`（允许丢 25% 帧）、`:100` `rc_resize_allowed = 1`（编码器内部降分辨率）。4K60 带宽不足时表现为「约 45fps + 更软的画面」，不会有任何错误提示——**这会让现场排查极难定位**。

**AV1 探测门槛已排除 4K60。** `codec.rs:1145-1152` 在 1080p 下就要求 `key_frame_time < 90ms && non_key_frame_time < 30ms`。

### 4.3 传输层

**分帧、MTU、单包上限全部不是瓶颈**（天花板在 1 GiB 级）：

| 项 | 值 | 出处 |
|---|---|---|
| BytesCodec 单 message | `usize::MAX`（≤ 0x3FFF_FFFF ≈ 1 GiB） | `libs/hbb_common/src/bytes_codec.rs:8,30` |
| 授权后上限 | `usize::MAX` | `src/server/connection.rs:1951` |
| WebRTC 分片 / 单消息 | 60000 B / 1 GiB | `libs/hbb_common/src/webrtc.rs:139,159` |
| WebSocket 单帧 / 单消息 | 16 MiB / 64 MiB | `libs/hbb_common/src/websocket.rs:40-41` |

**KCP/UDP 直连带宽够，但会先崩在时延上。**

`kcp-sys 938eda3 src/ffi_safe.rs:6,36-46`：MTU 1200、mss 1176、`sndwnd=rcvwnd=1024`、`nodelay=1`、`interval=10ms`、**`nc=1`（关闭拥塞控制）**。

- 在途窗口 = 1024×1176 ≈ **1.2 MB**
- 理论吞吐：RTT 50ms → **193 Mbps**；100ms → 96 Mbps；200ms → 48 Mbps
- → **窗口不是 4K60 的瓶颈**
- 但 `nc=1` 意味着无拥塞控制：丢包时不会退让，只会持续重传。排队时延上升 → 直接喂给 `TestDelay` 的排队测量 → 触发 QoS 降帧。

`nc=0` 是可选的（`src/kcp_stream.rs:35-43` + `src/common.rs:2855-2859` 的 `get_kcp_cc_enabled`），但项目自己的注释解释了为什么默认不开：*"nc=1 deepens real congestion, while nc=0 ... treats random loss as congestion, RTO backoff collapses cwnd to 1 ... Undecidable without a shaped link, so keep what users run today"*。**这是个诚实的权衡记录，改它需要实测数据支撑。**

**中继是硬墙。**

`rustdesk-liusir/apps/server/src/relay_server.rs:41-45`：

```rust
static DOWNGRADE_THRESHOLD_100: AtomicUsize = AtomicUsize::new(66);          // 0.66
static DOWNGRADE_START_CHECK: AtomicUsize = AtomicUsize::new(1_800_000);    // 30 min
static LIMIT_SPEED: AtomicUsize = AtomicUsize::new(4 * 1024 * 1024);        // 4.19 Mbps
static TOTAL_BANDWIDTH: AtomicUsize = AtomicUsize::new(1024 * 1024 * 1024); // 1.07 Gbps
static SINGLE_BANDWIDTH: AtomicUsize = AtomicUsize::new(16 * 1024 * 1024);  // 16.78 Mbps
```

- **单会话 16.78 Mbps**，30 分钟后若超过 0.66×上限则**永久**降到 **4.19 Mbps**（`:551-566`）
- `docker-compose.yaml` 未覆盖这些环境变量 → 生产即默认值
- 令牌桶**不丢包、只阻塞**（`async-speed-limit` 的 `consume` 返回 sleep 时长），所以超限表现为延迟单调增长，直到 30 秒超时断链

→ **走中继：4K60 不可行，4K30 也只有勉强够用的余量（4.78 Mbps 默认档可以，Best 档 8.65 Mbps 可以，再高就撞墙）。**

**发送队列无界，靠 stale 丢弃做背压。**

`src/server/connection.rs:586-587`：

```rust
let (tx, mut rx) = mpsc::unbounded_channel::<(Instant, Arc<Message>)>();
let (tx_video, mut rx_video) = mpsc::unbounded_channel::<(Instant, Arc<Message>)>();
```

`src/server/connection.rs:511-518`：`STALE_VIDEO_FRAME_MS = 1000`、`FORCE_KEYFRAME_INTERVAL = 1s`、关键帧永不因 stale 被丢（`:521-540` 的 `!is_key`）。

**关于 `try_wait_next(300ms)` 的一个重要更正**：初看像「每帧等对端回执最多 3 秒」，但 `src/server/connection.rs:1115` 的条件是 `if !conn.video_ack_required || stale`，而 **`video_ack_required` 在 `src/` 里没有任何设置点**（`connection.rs:413,652,1115,2909` 是全部出现位置，`652` 初始 `false`，`2909` 从 `LoginRequest` 读，但客户端从不发 `VideoReceived`——`grep VideoReceived src/client.rs src/client/io_loop.rs` 无命中）。

→ **对原生客户端，通知在消息出队瞬间就发出，`try_wait_next` 立即 break。真正的背压语义是「发送队列排空速度」= 线速，不是 RTT。** 这对 4K60 仍是限制（线速跟不上就拖住采集线程），但比「每帧等 RTT」轻。Web 端（`set_video_ack_required` 由 Web 客户端设置）则会退化成每帧等 RTT，60fps 立刻不可达。

### 4.4 帧率链路：60 有五道闸

| # | 闸 | 位置 | 数值 |
|---|---|---|---|
| F1 | QoS 默认 fps | `src/server/video_qos.rs:51` | `FPS = 30`（`custom_fps` 未设时即上限） |
| F2 | QoS 增速受限 | `src/server/video_qos.rs:470-476` | Balanced 档 `normal_fps = 20` 只把**每样本步长**从 1 压到 0；另有 `+1/3样本`、`+5`、`+10%/+20%` 三条上抬路径 |
| F3 | QoS 取所有观看者的最小值 | `src/server/video_qos.rs:818-839` | `adjust_fps` 取 `min(delay.fps)`，并 `clamp(MIN_FPS, highest_fps)` |
| F4 | 采集循环 `spf` 节流 | `src/server/video_service.rs:1032-1034` | `if elapsed < spf { sleep(spf - elapsed) }`——超时则既不 sleep 也不补帧 |
| F5 | 客户端反向砍半 | `src/client/io_loop.rs:1580-1586`、`1618-1636` | 直连按解码 fps 的 90%、中继按 80%；拥塞时 `auto_fps = limited_fps / 2` |

**F2 的真实约束比「封顶 20」温和，但仍是慢速爬升。** `normal_fps = 20` 只影响 `avg_delay < 50ms` 分支里的**这一条**步长：`let mut step = if fps < normal_fps { 1 } else { 0 };`（`video_qos.rs:505`）。同函数里还有三条上抬路径能越过它：

- `quick_increase_fps_count >= 3` 时强制 `step = 5`（`video_qos.rs:506-510`）
- `avg_delay < 150ms` 且 `increase_fps_count >= 3` 时无条件 `fps += 1`（`video_qos.rs:544-548`）
- `recover()` 在 `good_samples == 3` 时 `current_fps + current_fps/5`（20% 增幅，`video_qos.rs:167-179`），以及 `accelerate_startup` 的翻倍（`video_qos.rs:200`）

所以 60 并非被 `normal_fps` 硬封顶。真正的阻力是**爬升速度**，而爬升速度分两种情形：

- **若 `accelerate_startup` 仍可用**（`startup_good_samples != u8::MAX`）：每 2 个干净样本 `fps = max(fps, current_fps*2).min(cap)`（`video_qos.rs:196-200`）。从 `INIT_FPS = 15` 起 15→30→60 只需 **4 个样本 ≈ 4 秒**。这是最快路径，但**一次就够它永久失效**：`braked || excess >= 50 || current_fps >= cap` 任一成立即 `startup_good_samples = u8::MAX`（`video_qos.rs:191-193`），此后不再翻倍。
- **翻倍路径失效后**：只剩 `quick_increase_fps_count >= 3` 的 `+5`（`video_qos.rs:506-510`）与 `increase_fps_count >= 3` 的 `+1`（`video_qos.rs:544-548`），两者都要连续 3 个干净样本才各触发一次，即**每 3 个样本合计 +6**（样本节奏 1 秒一个，`connection.rs:505` `TEST_DELAY_TIMEOUT = 1s`）。从 15 爬到 60 是 **8 轮 × 3 秒 = 24 秒**（15→21→27→33→39→45→51→57→60）。

而 `avg_delay > 50ms` 会把 `quick_increase_fps_count` 归零（`video_qos.rs:551-553`），所以 **4K60 的 22–40 Mbps 本身就抬高排队时延，反而让爬升反复重来**——这是「4K + 60」比单独任一者更难的自锁效应。

**F5 是不可逆的。** `last_auto_fps` 只在收到 `option.custom_fps > 0` 时清空（`io_loop.rs:830-833`），而自动降帧回传的字段与用户手动设置的是同一个 → **一次自动降帧会覆盖用户的 60fps 设置，且用户看不出是谁改的**。

**公网场景还有一道额外的门**：`src/client.rs:3413-3431` 与 `flutter/lib/common/widgets/dialog.dart:1839-1846`，`using_public_server() && !direct` 时 FPS 滑块整体隐藏且 `custom_fps` 被压回 30。自建 hbbs 场景下 `using_public_server()` 为 false（`src/common.rs:2456-2457`），此门不生效。

### 4.5 解码与渲染层

**解码器没有 4K 限制，能力探测却只做 720p。**

- `libs/scrap/src/common/codec.rs:428-470` 的 `supported_decodings` 只报 codec 支持，不含分辨率上限
- hwcodec 探测样片是 `DATA_H264_720P` / `DATA_H265_720P`（`ec38eba/src/ffmpeg_ram/decode.rs:256-300`）
- Windows 只看 profile + hybrid（`ec38eba/cpp/common/platform/win/win.cpp:545-578`）

→ **4K 解码能力同样不会被提前发现**，只会在真实会话中变成高 CPU 或掉帧。

**硬解必然带来 CPU 回读 + 两次软件转换。**

`libs/scrap/src/common/hwcodec.rs:360` 的解码线程数 `codec_thread_num(16)`，而 `codec_thread_num` 在 `libs/scrap/src/common/codec.rs:977-1024` 里 `res = min(res, max/2)`、`res = min(res, memory/2)`，Windows 还要按 CPU 占用率再打折。

硬解后 `libs/scrap/src/common/hwcodec.rs:384-412` 的 `to_fmt` 做 NV12 → I420 → ARGB 两次转换，4K 单帧输出缓冲 15360×2160 = **31.6 MiB**，60fps 约 **1.9 GB/s 单线程内存写**（注释自己写了 `// I420ToARGB is much faster than NV12ToARGB in tests on Windows`）。

**渲染路径决定 4K60 是否可能，而默认值并不利：**

| 平台 | 零拷贝 GPU 纹理 | 默认 | 每帧代价（软渲染） |
|---|---|---|---|
| Windows | ✅ vram + texture render | 默认开（Win10+） | — |
| Linux | ✅ texture render | 默认开 | — |
| **macOS** | ✅ 但需 `texture-render = "Y"` | **默认关**（`ui_interface.rs:189-220`） | 每帧新建/销毁 4K `ui.Image`，31 MB 拷贝 |

macOS 软渲染路径 `flutter/lib/models/model.dart:1978-1993` 每帧 `decodeImageFromPixels` 新建 `ui.Image` 并 `notifyListeners()` → Flutter 重建。**这是在 macOS 客户端上看 4K60 的主要障碍**（受控端侧则是 Retina 放大，见 §4.1）。

Windows 的零拷贝还需要 `allow-d3d-render`（`libs/scrap/src/common/codec.rs:892-895`，默认关）与 vram 特性三者齐备。

---

## 5. 判定：分场景

| 场景 | 4K60 可行？ | 理由 |
|---|---|---|
| Windows ↔ Windows，直连，NVENC/QSV/AMF | **改造后可行** | 编码器支持 4K60；DXGI 无 fps 上限；老 GPU 的 6 GB/s 内存流量是主要风险 |
| Windows ↔ Windows，走中继 | **不可行** | 16.78 Mbps 硬顶 < 4K60 需求 |
| macOS 受控端（Apple Silicon，HEVC） | **改造后可能可行，但需实测** | 两个未知：目标屏的实际 `width()` 是否被 Retina 放大到 7680；CGDisplayStream 的 4K60 出帧能力 |
| macOS 客户端（观看端） | **改造后可行** | 需打开 texture-render，否则软渲染 31 MB/帧 |
| Linux X11 受控端 | **不可行** | 同步全屏回读 + 全帧 memcmp，无 XDamage |
| Linux Wayland 受控端 | **改造后可行** | `always-copy=true` 与逐行裁剪要改，管道未协商宽高/帧率 |
| Linux DRM 受控端 | **改造后可行** | 唯一已为高刷设计的通道（`demand_fps_of` clamp 1..max），但 `STILL_FPS=30` 会把它压回去 |
| 任意平台，VP9/AV1 软编 | **不可行** | 4K60 = 4.98 亿像素/秒，单帧预算 16.6 ms；线程上限 `min(cores/2, mem/2)` |
| Web 客户端 | **不可行** | WebSocket 单帧 16 MiB + 逐消息 `to_vec` 拷贝，且 `set_video_ack_required` 会让背压退化成每帧等 RTT |

---

## 6. 改造清单（按投入产出排序）

### 6.1 必须改（不改就没有 4K60）

> ⚠️ **本节优先级已被 `tasks/plan-4k60.md` 重新划分**：真正「不做就完全没有」的只有 R1；R3 拆成 R3a（补 fps 字段，P0）与 R3b（触发重建，P1）；R2 属 P1；R4 已证伪降级；R5 是运维配置。阅读本节时请以 plan 的阶段表为准，本表保留原始的逐项技术细节。
>
> ✅ **落地状态**：**R1、R2、R3a、R3b 已实现**（见 `tasks/plan-4k60.md` §9 rev8–rev10）。实际数据：4K60 Balanced 从 **4.78 Mbps 提到 22.22 Mbps**（H.264）/ 16.67（H.265）/ 11.11（VP9/AV1）；≤30fps 的会话码率逐位不变；`cargo test --lib` 233 passed。以下 R1–R3 的描述是**改造前的状态**，读时请对照 plan。

| # | 改什么 | 位置 | 说明 |
|---|---|---|---|
| R1 | 码率公式引入 fps 项 | `libs/scrap/src/common/codec.rs:933`、`libs/scrap/src/common/hwcodec.rs:258` | 让 `base_bitrate` 接受 fps，或按 `fps/30` 缩放。**这是单项收益最大的一处**，不改它任何其他改动都被 4.78 Mbps 掐死 |
| R2 | 消除「高分辨率 BPP 衰减」 | 同上 | 4K 每像素比特只有 1080p 的 43%。可考虑给高分辨率单独的 factor 下限，或改用 bpp×像素数的模型 |
| R3 | 编码器 fps 可设 | `libs/scrap/src/common/hwcodec.rs:83`、`libs/scrap/src/common/vram.rs:78` | **不能只加一个 setter**：hwcodec 的 `framerate` 只是构造参数（`ec38eba/cpp/ffmpeg_ram/ffmpeg_ram_encode.cpp:135`、`ec38eba/cpp/common/util.cpp:44-45`），改它必须重建编码器。可行的做法是让 `check_qos` 在 `spf`/fps 变化时 `bail!("SWITCH")` 走既有重建路径（该机制已存在，见 `video_service.rs:1487-1491`），代价是每次 fps 变化重建一次编码器——按 QoS 逐秒爬升的节奏，这在爬升期间会频繁重建，**需要节流或在爬升结束后一次性应用**。另需先给 hwcodec 补 `fps` 字段（现在 `HwRamEncoderConfig` 根本没有 fps，`libs/scrap/src/common/hwcodec.rs:46-53`） |
| R4 | 解耦 QoS 的 `normal_fps` | `src/server/video_qos.rs:470-476` | ~~`(10,20)` 这类硬编码让 60fps 永远回不去~~ **该判断已被证伪（见 `tasks/plan-4k60.md` §3.2 rev4）**：`tests/startup.rs:21` 的既有测试已断言 cap=60/120 能到达上限，`normal_fps` 只影响 3 个样本。真正的门是 `fps_cap()` 起点为 30。R4 因此降级为可选清理 |
| R5 | 中继带宽上限 | `relay_server.rs:44` | 16.78 Mbps 是运维决策，不是代码问题。**4K60 必须走直连**，或把 `SINGLE_BANDWIDTH` 提到 ≥50 Mbps（需评估中继成本） |

### 6.2 强烈建议（决定体验成色）

| # | 改什么 | 位置 | 收益 |
|---|---|---|---|
| R6 | macOS 改 ScreenCaptureKit | `libs/scrap/src/quartz/` | 同时解决 4K60 性能与 Retina 重复采集。**工作量最大的一项**，但 CGDisplayStream 在 4K60 上是本方案最大未知数 |
| R7 | macOS 默认开 texture-render | `src/ui_interface.rs:189-220` | 一行改动，省掉每帧 31 MB 软渲染。需先确认 CI 里记录的「开纹理有闪烁」是否已修复（`flutter-build.yml:868`） |
| R8 | 采集零拷贝或减少全帧搬运 | `dxgi/mod.rs:508`、`quartz/frame.rs:41`、`common/mod.rs:124` | 4K 单帧 33 MB × 2–3 次。可考虑：首帧才 `would_block_if_equal`、直接 NV12 采集、libyuv 分片并行 |
| R9 | 硬件编码器支持 `force_keyframe` | `libs/scrap/src/common/codec.rs:78-80`（trait 默认实现） | 当前是**有意的空操作**（注释：只靠重启的编码器保持不变）。4K60 下重建代价上升，值得重新评估。**hwcodec 侧目前没有该能力**：RAM 只有 `set_bitrate`（`ec38eba/src/ffmpeg_ram/encode.rs:144`），VRAM 的 `framerate`/`gop` 只在构造时传入（`ec38eba/cpp/ffmpeg_vram/ffmpeg_vram_encode.cpp:480-484`），全仓 grep `force_keyframe\|pict_type\|I_FRAME` 无 setter → **需要同时改 hwcodec 的 C++ 与 Rust 绑定**，不能只改客户端 |
| R10 | 4K 能力探测 | `libs/scrap/src/common/hwcodec.rs:689` | 当前只探 720p，4K 不可用时会在真实会话中静默劣化 |
| R11 | 客户端解码队列深度 | `src/client.rs:112`（120 帧） | 队列存的是**编码后**帧，内存不是问题；但 60fps 下 120 帧只有 2 秒余量，且 `io_loop.rs:1644-1656` 以 `容量/2` 为容忍阈值——60fps 时等于 1 秒就开始请求关键帧 |
| R12 | `change_resolution` 支持刷新率 | `src/platform/windows.rs:3131`、`linux.rs:2127`、虚拟显示器三处 `sync: 60` | 当前 `Resolution` 结构只有宽高（`flutter/lib/models/model.dart:4495`），`resolutions()` 用 `EnumDisplaySettingsW` 遍历后把 `dmDisplayFrequency` 丢掉（`src/platform/windows.rs:3082-3105`），`change_resolution_directly` 也不设 `DM_DISPLAYFREQUENCY` → **客户端既看不到也无法切到 60Hz**，若物理屏正好在 30Hz 省电模式，4K60 无从谈起 |

### 6.3 明确不做

- **中继链路上的 4K60**：16.78 Mbps 硬顶 + 令牌桶阻塞语义，改造成本远超收益。应明确「4K60 仅限直连」。
- **VP9/AV1 软编 4K60**：单帧 16.6 ms 预算，`codec_thread_num` 上限 `min(cores/2, mem/2)`，无 4K 专用预设。
- **Web 客户端 4K60**：WebSocket 单帧 16 MiB 与逐消息拷贝，是架构级限制。

---

## 7. 投入判断

按改动面粗估（不含实机调优与回归）：

| 组合 | 涉及 | 判断 |
|---|---|---|
| R1+R2（码率模型） | `codec.rs` 与 `hwcodec.rs` 两个函数 | **半天到 1 天，收益最大**。纯公式改动，不碰编码器创建，可用现网直连立即验证 |
| R4（QoS 爬升目标） | `video_qos.rs` 一处常量段 | **半天**。需想清「按 `fps_cap` 比例」还是「按画质档」定 `min_fps/normal_fps`，并补单测（该文件有现成测试基建，`test_now` 虚拟时钟） |
| R3（编码器 fps） | 需动 hwcodec 子模块 + `video_service.rs` 重建触发 | **2–4 天，且跨仓库**。因为改 fps 必须重建编码器，还要处理 QoS 爬升期间的频繁重建 |
| R8（采集降低搬运） | 平台相关 3 处 | **3–5 天**，需按平台分别实测 |
| R6（ScreenCaptureKit） | macOS 采集层重写 | **1–2 周**，需真机验证 |
| R7+R10+R12（默认值与探测） | 3 处独立小改 | **1–2 天** |
| R9（force_keyframe） | hwcodec C++ + Rust 绑定 | **3–5 天**，且需重编 hwcodec 并在三平台硬件上验证 |

**建议推进顺序（已被 `tasks/plan-4k60.md` 修订：R1+R3a 先行，R4 降为可选）**：R1 → R3（编码器 fps）→ R2 → 再评估 R8 采集 → macOS 的 R6/R7 单独立项。

> **本段已被 `tasks/plan-4k60.md` 取代，保留仅作历史记录。** 原理由是「R1+R2 解决画质糊、R4 解决帧率爬不上来」，但 R4 的前提已被证伪：60fps 爬不上去不是 `normal_fps` 导致的（既有测试证明能爬到 cap），而是客户端根本没把 `fps_cap` 设到 60。因此正确顺序是 **R1（码率按 fps 缩放）→ 实测 → R3a（编码器 fps）→ R2（等比模型）**，R4 可有可无。详见 `tasks/plan-4k60.md` §1/§3.2。

---

## 8. 验证方法（建议先于改动执行）

当前缺少任何 4K60 的实测基线，以下三项应优先取得：

1. **码率基线**：直连、4K、静止桌面、`quality = Balanced`，抓 `qos_trace` 日志确认实际 `bit_rate` 是否等于算出的 4775 kbps（`as u32` 截断，不是 4776）。埋点在 `src/server/video_qos.rs:574-581`，字段含 `delay/base/excess/avg/bad/good/braked/fps/ratio/reduce_bitrate`。**注意这是 `log::trace!`**，需把日志级别开到 trace 才能看到，否则默认 `debug` 级日志文件里没有这条。
2. **帧率基线**：同一会话下 `fps` 的实际稳态值。按 §4.4 的分析，翻倍路径可用时约 4 秒到位，失效后需约 24 秒（TestDelay 每秒一个样本），且每次 `avg_delay > 50 ms` 就重新计时。这一条能直接证实或证伪「60 能否稳住」。
3. **采集能力基线**：Windows 用 DXGI 单独测 4K60 的出帧率与 CPU；macOS 先确认 Retina 下 `display.width()` 报的是 3840 还是 7680——**这一个数字就能判定 macOS 是否需要 R6**。

这三项都不需要改代码，`qos_trace`（调至 trace 级）与现有日志已足够。

---

## 附录：本文引用的一致性说明

- 采集层与解码层结论分别来自两个独立只读审计，本文对其关键数字做了复算（如 4K 单帧字节数、KCP 窗口吞吐、码率公式）。
- 「4K60 需 20–40 Mbps」为屏幕内容经验值 + 公开基准（Google VP9 推荐设置 25.2 Mbps、YouTube 4K60 ingest 35–50 Mbps），非本仓库实测。
- 「硬件支持 4K60」为芯片厂商公开能力，非本仓库实测；**本文所有判断的落点是「本代码库能否产出 4K60」，而非「硬件能否」**。
- `video_ack_required` 的语义经过交叉核对（`connection.rs:413/652/1115/2909` 四处的完整出现集 + 客户端 grep 零命中），修正了「每帧等 RTT 最多 3 秒」的初步误读。
- 码率算式的 `factor` 数值经 Python 复算：1080p 2777 kbps、4K 4775 kbps、4K Best 8653 kbps（均为 `as u32` 截断后的整数，非四舍五入）。
