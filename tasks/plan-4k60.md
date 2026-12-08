# 4K@60fps 推进计划（t4 rev17）

> 输入：`rustdesk-app/tasks/feas-4k60.md`（t3，可行性分析，本文不重复其结论推导）。
> 本文记录推进计划、实现状态与验证边界；历史 `文件:行` 为当次复核位置，后续改动可能造成偏移。
> 复核基线：rustdesk-app `03bb861df`（feat/udp-punch）、rustdesk-liusir `9dd151b`、hwcodec `ec38eba`。
> 编号约定：`R1`–`R12` 沿用 t3 的改造清单编号，便于跨文档对照；`P0`–`P3` 为本次新增的阶段划分。
> 所有码率数字均由本机按 `base_bitrate` / `calc_bitrate` 逐行复算（见 §3.1 的复算脚本），单位 Mbps，非 Android、H.264。
> 修订记录：见 §9。本文经 4 轮自审，订正了三处会在实施时直接踩坑的错误——fps 因子的乘算顺序、R4 是否属于 P0、以及 8K 的截顶顺序。**若只读一句话：P0 只需 R1+R3a，且必须先把客户端 fps 设到 60 才能测出效果。**

---

## 0. 当前执行计划（rev17）

**当前基线：P0、P1 已实现；P2 的节拍器和大尺寸软编限帧已实现。真实 4K60 直连尚未验收。**「≤30fps 保持原行为」是实现约束与测试目标，不代表已完成三平台、全场景零回归验收。

| 顺序 | 工作 | 完成条件 | 本轮状态 |
|---|---|---|---|
| 1 | 生产链路四段耗时 trace | 采集、转换、编码、发送入队独立计时；记录无帧/无输出/错误；静态刷新单独标记；默认日志级别不读取计时器 | 已实现（§5.4）；真实会话日志采样随第 3 项完成 |
| 2 | 本机代码验证与最小化检查 | 普通库测试通过；服务端修改文件格式通过；检查新增运行路径，保持既有编码、限帧、重建和错误处理语义 | 已完成：最终普通库测试 234 passed、`hwcodec` 库测试 235 passed；修改文件格式与最小化检查通过（§5.1） |
| 3 | 真实 4K60 直连验收 | 两端明确直连、物理采集 3840×2160@60Hz、客户端请求 60fps、实际硬编；采集至少 60 秒稳定动态画面，记录客户端 fps 中位数、实际码率、文字画质、CPU 与分段耗时 | 待具备设备和真实会话；本机 2.9K 数据不能代替 |
| 4 | 按实测选择下一项 | 硬编协商失败先修协商；硬编下仍不达标才根据 trace 决定采集或渲染优化 | R7/R8/R6、P3 继续按需 |

本轮只推进第 1、2 项并完善第 3 项的采样口径。当前改动保留在工作区，暂不提交。

**2026-12-08 实测补录**：已完成华为 nova 9 的局域网直连联调。固定 1920×1200、H.265、quality=2.0 的 60 秒动态文字采样，服务端平均发送入队约 59.9fps，手机报告 57–59fps、文字清晰。高分辨率阶段曾由客户端反馈将上限压至约 26fps；尚未完成真实 4K60 验收。关闭 trace 的补充采样发生观看者与画质变化，不能用来量化日志开销。临时 IP 访问、测试进程与动态页面均已清理，显示模式已恢复。详见 [测试记录](test-4k60-rev17-2026-12-08.md)。

**下一轮顺序**：先取得客户端解码后端、解码耗时与渲染/视频队列证据，或使用已验证的高分辨率客户端；再按单观看者、固定尺寸/画质、预热后 60 秒采样的口径补齐同条件 30/60 与 trace 开/关对照；最终完成真实 4K60 直连验收。当前结果不支持立即重写服务端采集链路，R7/R8/R6 继续按需。

---

## 1. 推进策略

**整份计划只围绕一个开关展开：`fps_cap > 30`。凡是 30fps 及以下的会话，行为逐位不变；凡是 60fps 的会话，码率按 fps 与像素等比放大到 22 Mbps 级。这样既解决了 4K60，又不用为现网用户付任何回归代价。**

一句话排序：**P0（R1+R3a，零回归，当天可验，4K60 到 9.55 Mbps）→ 实测门 → P1（R2 等比 + R3b，零回归，4K60 到 22.2 Mbps；R4 为可选清理）→ P2（R8+R7+R6）→ P3（R5/R9/R10/R11/R12）**。

### 三条贯穿全文的硬约束

1. **P0 必须在 30fps 会话上逐位不变。** 这不是靠「近似相等」保证的，而是靠设计：缩放因子是 `fps.max(30) as f32 / 30.0`，`fps_cap ≤ 30` 时会话因子恒为 `1.0`，乘 1.0 后浮点结果与原值逐位相同。见 §3.1。
2. **不碰协议。** `custom_fps` 已能从 UI 一路到达 `VideoQoS.user_custom_fps`（`src/server/connection.rs:5017-5022` ← `src/client.rs:3621-3636` ← `flutter/lib/common/widgets/dialog.dart:1849-1872`），闸门全在服务端，无需新增字段。
3. **缩放因子挂「客户端要求的 fps 上限」，不挂瞬时 fps。** 瞬时 fps 启动时为 `INIT_FPS=15`（`src/server/video_qos.rs:54`），若按它缩放会在开机瞬间把码率腰斩；静态画面降帧时画质还会跟着掉。取 `fps_cap`（`src/server/video_qos.rs:273-281`）才稳定。

---

## 2. 阶段划分与验收门

| 阶段 | 包含 | 零回归？ | 4K60 Balanced | 验收门 | 状态 |
|---|---|---|---|---|---|
| **P0** | R1、R3a | ✅ **严格**（30fps 逐位不变） | **9.55 Mbps** / 60fps | 1080p30 与 4K30 码率逐位不变；`video_qos` 23 个既有单测全绿；**客户端设 60fps 后**直连 4K 实测 fps 中位数 ≥55 | ✅ **已实现**（rev8） |
| **P1** | R2、R3b | ✅ 是（同样门控在 fps>30） | **22.22 Mbps** | 同上回归门 + 文字场景边缘无可辨块效应 | ✅ **已实现**（rev9） |
| **P2** | 节拍器、软编回落防线、耗时 trace、R7、R8、R6 | 保留 ≤30fps 既有路径是约束；非完整零回归验收 | 超过 4.5 MP 的软编会话帧率上限 **30 fps**，不保证达到 30 | 完整 4K60 需硬编；以真实会话耗时、fps、码率与画质联合验收 | 🔶 节拍器与软编防线已实现；trace 已落代码（rev17）；R7/R8/R6 按需 |
| **P3** | R5、R9、R10、R11、R12 | 各自独立 | — | 单独立项，不阻塞 P0–P2 | ⬜ 未开始 |

**P0 与 P1 以 ≤30fps 保持原行为为约束。** P1 已选择 P1-b（等比）。若高帧率仍不达标，先核对硬编协商，再看节拍和生产链路耗时；不能仅凭 fps 偏低就断言瓶颈在采集。

> **P0 与 P1 已于 rev8/rev9 落地**；当轮测试与 diff 见 §9。当前状态以 §0 为准；真实会话验收仍待完成，不能将历史测试结果当作最新工作区验证。

---

## 3. 逐项实施方案

### 3.1 R1 + R3a（P0）：码率按 fps 上限缩放

#### 复算基线（先固定事实）

现行链路：`base_bitrate(w,h)`（`libs/scrap/src/common/codec.rs:933`，最近预设 + 像素线性插值）→ `calc_bitrate` 里 `let base = base_bitrate(...) as f32 * ratio;`（`libs/scrap/src/common/hwcodec.rs:259`）→ 再乘指数 `factor`（`:260-281`）→ `(base * factor) as u32`。

关键点：**`factor` 是 `base` 的函数且随 `base` 增大单调趋近 1.0**。所以 fps 因子乘在 `factor` 之前还是之后，结果完全不同：

| 位置 | 4K Balanced @60fps | 说明 |
|---|---|---|
| 乘在 `factor` 之前（初版错误做法） | 7.88 Mbps | `base=6700 → factor=1.175 → 7876` |
| **乘在 `factor` 之后（正确做法）** | **9.55 Mbps** | `4775 × 2 = 9551`（`as u32` 截断） |

⇒ **实现必须是「先算完今天的值，再乘以 fps 因子」**，即放在各 `bitrate` 函数的最后一行。

#### 决策：因子取 `fps_cap`，且只在 >30 时生效

```rust
let scale = (fps.max(30) as f32) / 30.0;
```

- `fps_cap ≤ 30` → `scale == 1.0` → 乘 1.0，**浮点逐位不变**（IEEE 754 下 `x * 1.0 == x`）。
- `fps_cap = 60` → ×2；`120` → ×4。
- 用 `fps.max(30)` 而不是直接 `fps`，是为了让「用户手动设 27fps」这类低于 30 的设置也不被缩小——今天的 30 是事实基准，缩小它没有意义。

#### 数值结果（已复算）

| 分辨率 | 画质 | 今天 @30fps | @60fps（P0 后） | 30fps 回归 |
|---|---|---|---|---|
| 1080p | Low / Balanced / Best | 2.07 / 2.78 / 4.58 | 4.15 / 5.55 / 9.17 | **0.0%** |
| 1440p | Low / Balanced / Best | 3.00 / 4.00 / 5.79 | 6.00 / 8.00 / 11.57 | **0.0%** |
| 4K | Low / Balanced / Best | 4.17 / 4.78 / 8.65 | 8.33 / **9.55** / 17.31 | **0.0%** |

⚠️ 表内是四舍五入后的展示值。**实现是 `(base * factor) as u32` 的 f32 截断，不是四舍五入**，所以精确的整数是 `2073 / 2777 / 4583`、`3000 / 4000 / 5785`、`4166 / 4775 / 8653`；60fps 对应 `4146 / 5555 / 9167`、`6000 / 8000 / 11571`、`8333 / 9551 / 17307`。写单测必须用这些整数（见下方断言表）。

复现脚本（已逐位对齐 Rust 的 f32 语义；**必须模拟 f32 与 `as u32` 截断，否则算出的整数与测试不符**）：

```python
import struct
def f32(x): return struct.unpack('f', struct.pack('f', x))[0]
PRESETS=[(640,480,400),(800,600,500),(1024,768,800),(1280,720,1000),(1366,768,1100),
 (1440,900,1300),(1600,900,1500),(1920,1080,2073),(2048,1080,2200),(2560,1440,3000),
 (3440,1440,4000),(3840,2160,5000),(7680,4320,12000)]

def base_bitrate(w,h):
    px=w*h
    pp,pb=min(((pw*ph,b) for (pw,ph,b) in PRESETS), key=lambda t: abs(t[0]-px))
    return int(round(pb*(px/pp)))          # Rust 侧是 .round() as u32

def factor(b,h264=True):
    th,dec=f32(2000.0),f32(0.001)
    if h264:
        return f32(f32(1.0)+f32(1.0)/f32(f32(1.0)+f32(f32(b-th)*dec))) if b>th else f32(2.0)
    return f32(f32(1.0)+f32(0.5)/f32(f32(1.0)+f32(f32(b-th)*dec))) if b>th else f32(1.5)

def today(w,h,ratio,fps=30,h264=True):
    b = f32(f32(base_bitrate(w,h))*f32(ratio))
    prod = f32(b*factor(b,h264))           # 先算完今天的值
    return int(f32(prod*f32(max(fps,30)/30.0)))   # 再乘 fps 因子，最后 as u32 截断
```

`today(3840,2160,0.67,30)` → `4775`，`today(3840,2160,0.67,60)` → `9551`。

#### 改动面（5 个文件，全部机械加法）

1. **`libs/scrap/src/common/codec.rs:933` 保持签名不动**，新增一个纯函数（不改任何既有调用点）：

   ```rust
   pub fn fps_scale(fps: u32) -> f32 {
       (fps.max(30) as f32) / 30.0
   }
   ```

2. **四个编码器配置结构体各加 `fps: u32`**：
   - `libs/scrap/src/common/hwcodec.rs:46-53` `HwRamEncoderConfig`
   - `libs/scrap/src/common/vram.rs:41-48` `VRamEncoderConfig`
   - `libs/scrap/src/common/vpxcodec.rs:432-443` `VpxEncoderConfig`
   - `libs/scrap/src/common/aom.rs:44-49` `AomEncoderConfig`

3. **四个码率函数在返回前乘 `fps_scale`**（注意：hwcodec/vram 必须乘在 `factor` 之后）。**只有 hwcodec 那条是纯增量；另外三条要加形参，因此调用点也要改**：

   | 函数 | 改动 | 需同步的调用点 |
   |---|---|---|
   | `libs/scrap/src/common/hwcodec.rs:258-282` `calc_bitrate` | 加 `fps: u32` 形参，末行 `(base * factor) as u32` → `((base * factor) * fps_scale(fps)) as u32` | `:255` `bitrate()` 转调、`:72` 构造、`libs/scrap/src/common/vram.rs:288` |
   | `libs/scrap/src/common/vram.rs:288` `VRamEncoder::bitrate` | 加 `fps` 形参并透传给 `calc_bitrate` | `libs/scrap/src/common/vram.rs:167`（`set_quality` 内，可直接用 `self.ctx.d.framerate`——`VRamEncoder` 已持有 `ctx: EncodeContext`，无需新字段） |
   | `libs/scrap/src/common/vpxcodec.rs:356-359` `bitrate` | 无 `factor`，加 `fps` 形参后末行乘 `fps_scale` | `:114`（`new` 内，用 `config.fps`）、`:242`（`set_quality` 内，用 `self.fps`） |
   | `libs/scrap/src/common/aom.rs:358-361` `bitrate` | 同上 | `:120`（`new` 内）、`:268`（`set_quality` 内） |

   `vpxcodec` / `aom` 的编码器结构体（`libs/scrap/src/common/vpxcodec.rs:46-54` `VpxEncoder`、`libs/scrap/src/common/aom.rs:51-58` `AomEncoder`）当前**都没有 fps 字段**，而它们的 `set_quality` 需要 fps，因此这两个结构体各加一个 `fps: u32`（在 `new` 里从 config 初始化）。这是本项唯一需要动结构体定义的地方。

4. **硬编码赋值改为读配置**（R3a 的「透传」，此时传入值仍为 30，故行为不变）：
   - `libs/scrap/src/common/hwcodec.rs:83` `fps: DEFAULT_FPS` → `fps: config.fps as i32`
   - `libs/scrap/src/common/vram.rs:78` `framerate: 30` → `framerate: config.fps as i32`

5. **12 处构造点补字段**，除 `video_service.rs` 的 6 处外一律写 `fps: 30`（与今天完全一致）：
   - 真实值：`src/server/video_service.rs:675`、`:1126`、`:1146`、`:1154`、`:1165`、`:1171`
   - 固定 30：`src/server/video_service/static_refresh.rs:317`、`:746`、`:787`（能力探测，尺寸本就写死 1920×1080）
   - 固定 30：`libs/scrap/examples/benchmark.rs:92`、`:171`、`:260`、`libs/scrap/examples/record-screen.rs:102`

6. **`src/server/video_qos.rs` 暴露上限**（新增薄方法，不改 `highest_fps` 的可见性）：

   ```rust
   /// Frame rate the encoders should be configured for: the smallest cap
   /// among the connected viewers, never below the rate encoders have
   /// always been given.
   pub fn encoder_fps(&self) -> u32 {
       self.highest_fps().max(FPS)
   }
   ```

   **`.max(FPS)` 不是多余的**：编码器历来都按 30 建模，而 `fps_cap()` 在低帧率会话里会返回 5–29（用户把帧率拉到 24，或自动调帧降到 10）。若不加这个下限，那些会话的编码器声明会从 30 变成 5–29——属于既有路径上的行为变化，与本改动无关。加上后，**所有低于 30fps 的会话拿到的编码器参数与今天完全一致**（`fps_scale` 与 `high_rate_bitrate` 在这段区间本来就恒等于旧值），零回归从"公式上成立"变成"参数上也成立"。

7. **`src/server/video_service.rs:653-660`** 已持有 `video_qos` 锁并在 `setup_encoder` 之前取出 `spf`/`quality`，在同一处加 `let encoder_fps = video_qos.encoder_fps();`，随 `quality` 传入 `setup_encoder`（`:1072`）→ `get_encoder_config`（`:1104-1180`）。

#### 为什么零回归（PR 说明必须写）

`fps_cap()`（`src/server/video_qos.rs:273-281`）的返回值起点是 `custom_fps.unwrap_or(FPS)`，`FPS = 30`（`:51`）。三条路径都落在 30：

- 默认客户端未设 `custom-fps` → `fps_cap = 30` → `scale = 1.0`。
- 公网非直连被 `src/client.rs:3425-3431` 夹到 30 → `scale = 1.0`。
- 用户手动设 27fps → `fps.max(30) = 30` → `scale = 1.0`。

**只有 `custom_fps > 30` 才会放大码率**，而这正是用户显式要求 60fps 的唯一入口。

#### 验证

```bash
export PATH="$HOME/.cargo/bin:$PATH"
export VCPKG_ROOT=/Volumes/USB-DISK/toolchains/vcpkg   # 必须，否则 libs/scrap/build.rs:89 panic
cargo test --lib -- server::video_qos    # 基线 23 passed
cargo test -p scrap --lib                # 新增 fps_scale 单测
```

新增单测（`libs/scrap/src/common/codec.rs` 末尾 `#[cfg(test)] mod`），钉住三组值防止后人改预设表时静默漂移：

| 断言 | 期望 |
|---|---|
| `fps_scale(30) == 1.0` | 严格相等（回归钉子） |
| `fps_scale(60) == 2.0` | 严格相等 |
| `calc_bitrate(3840, 2160, 0.67, true, fps=30)` | `4775`（**回归钉子；不是 4776——`as u32` 截断了 .532**） |
| `calc_bitrate(3840, 2160, 0.67, true, fps=60)` | `9551` |
| `calc_bitrate(1920, 1080, 0.67, true, fps=30)` | `2777`（回归钉子） |

---

### 3.2 R4（P1 可选，不再是 P0）：QoS 爬升目标解耦

#### ⚠️ 前提已被推翻（rev4 订正）

初版把 R4 列为 P0，理由是 `src/server/video_qos.rs:470-476` 的 `(min_fps, normal_fps)` 硬编码「把 60fps 会话封顶在 20」。**这个说法是错的，本仓库自带的测试已经证伪它。**

`src/server/video_qos/tests/startup.rs:21` 的 `clean_startup_reaches_the_cap_without_waiting_for_slow_growth` 遍历 `(cap, budget) = [(3,1),(15,1),(30,2),(60,4),(120,6)]`，并在 `:43` 断言 `assert_eq!(qos.fps(), cap)`——**cap=60 与 cap=120 都在预算内到达上限**。我另按代码逐样本模拟，`normal_fps` 取 20 与取 `cap*2/3` 的结果几乎相同：

```
cap=60  normal=40: [20,21,27,28,29,35,...,55,55,55,60,60,...]   17 样本到 60
cap=60  normal=20: [20,20,26,26,26,32,...,56,56,56,60,60,...]   20 样本到 60
```

原因：`normal_fps` 只控制 `step` 初始值（`:505`），而 `step` 会被「连续 3 次 +5」覆盖（`:506-510`），另有独立的「连续 3 次 +1」（`:544-548`）。两条慢路径叠加后，`normal_fps` 的影响只有 3 个样本的差别。

#### 真正的门不在 `normal_fps`，而在「`fps_cap` 本身」

`fps_cap()`（`:273-281`）的起点是 `custom_fps.unwrap_or(FPS)`，`FPS = 30`（`:51`）。**只要客户端没有显式设 `custom-fps > 30`，QoS 就根本不会去爬 60——不是爬不上去，是目标从来不是 60。**

这也解释了为什么既有测试能把 cap 设成 60/120 并通过：测试直接往 `UserData.custom_fps` 塞了 `Some(fps)`（`tests/smoke.rs:13`），绕过了「客户端不发 60」这个真实入口。

⇒ **R4 从 P0 降级为「可选清理」**：`(min_fps, normal_fps)` 改为相对 `cap` 的比例本身是合理的可读性改进，但它**不是 4K60 的必要条件**，也不该占据 P0 的工期。P0 只需 R1 + R3a。

#### 方案：改为相对 `fps_cap` 的比例

```rust
let user_cap = user.fps_cap();          // 现状在 :495 才取，提前到此处
let normal_fps = (user_cap * 2 / 3).max(MIN_AUTO_FPS);
let min_fps = (user_cap / 3).max(MIN_AUTO_FPS).min(normal_fps);
```

| 会话 fps 上限 | 现行 (min, normal) Balanced | 新值 |
|---|---|---|
| 30（默认） | (10, 20) | (10, 20) ← **完全相同** |
| 60 | (10, 20) | (20, 40) |
| 120 | (10, 20) | (40, 80) |

`30 × 2/3 = 20`、`30 / 3 = 10`，**30fps 会话取值逐位相同**，这是本项零回归的依据。

#### 需要同步处理的细节

- `user_cap` 现状在 `:495` 才绑定，需提前到 `min_fps`/`normal_fps` 计算之前，并删掉后面的重复绑定。
- `min_fps` 参与 `:479` `let dividend_ms = DELAY_THRESHOLD_150MS * min_fps;`，以及 `:556-558` `if bitrate_first { fps = fps.max(min_fps); }`。新值更大意味着「延迟-帧率乘积」门槛同步放宽，与 `cap/3` 的比例自洽，语义（坏网络优先保帧率）不变。
- `:559` `fps = fps.max(MIN_AUTO_FPS.min(user_cap));` 兜底保持不动。

#### 验证（若决定做）

`src/server/video_qos/tests/startup.rs:21` 的 `clean_startup_reaches_the_cap_without_waiting_for_slow_growth` **已经覆盖了「cap=60 能到 60」这件事**，不需要再写一个同类测试。本项只需一个回归钉子：

- `a_thirty_fps_session_keeps_its_old_targets`：cap=30，断言 `(min_fps, normal_fps) == (10, 20)`。

若改完后 `clean_startup_...` 的 4 组 `(cap, base RTT, abr)` 组合有任何一组失败，说明改动超出了可接受范围，应放弃本项——因为它本来就不是必需品。

---

### 3.3 R2（P1）：码率模型改为 pixel×fps 等比（同样门控在 fps>30）

#### 问题

```
1080p: base = 2073×0.67 = 1389  < 2000 → factor = 2.0  → 2778 kbps
4K:    base = 5000×0.67 = 3350  > 2000 → factor = 1.43 → 4776 kbps
```

像素 4.0 倍，码率只有 1.72 倍 → 每像素比特只剩 43%。`factor` 本意是低码率补偿，但它随 `base` 单调趋近 1.0，形成「分辨率越高、单位像素预算越紧」的隐性倾向。P0 之后 4K60 是 9.55 Mbps，仍低于 20 Mbps 需求下限。

#### 关键设计决定：R2 也门控在 fps>30

**初版计划把 R2 描述成「一定带来回归、需拍板」，这是错的。** 只要把 R2 的锚定分支同样放进 P0 的 `fps > 30` 判定里，**30fps 会话（含 4K30）逐位不变**，而 60fps 会话能拿到完整等比。复算验证：

```
（§3.1 脚本加 p1b() 分支，门控 fps>30 && pixels>1080p）
1440p Low/Bal/Best @30fps: 3.00 / 4.00 / 5.79 → 3.00 / 4.00 / 5.79   (+0%)
4K    Low/Bal/Best @30fps: 4.17 / 4.78 / 8.65 → 4.17 / 4.78 / 8.65   (+0%)
8K    全部 @30fps:         +0%                                        （触顶前不变）
```

⇒ **R2 的门控版本是零回归的**，中继链路 16.78 Mbps 硬顶对 30fps 用户的既有影响完全不变，初版担心的「4K30 中继用户变卡」不再成立。

#### 两个可选模型（都零回归，差别在激进程度）

不变量：同一画质档下，码率 ∝ 像素数 × fps，常数取自 1080p30：

`kbps_per_pixel_fps = 2778 / (1920×1080×30) = 4.4657e-5`

| 模型 | 高于 1080p 时的 `base` | `factor` | 4K60 Balanced | 4K60 Best |
|---|---|---|---|---|
| **P1-a 温和** | 锚定到 1080p bpp，与预设取大 | 保留指数衰减 | 13.55 Mbps | 27.05 Mbps |
| **P1-b 等比（推荐）** | 同上 | 固定 2.0（H.264）/ 1.5 | **22.22 Mbps** | 49.75 Mbps |

`P1-b` 之所以推荐：它让「每像素每秒比特」在整个分辨率区间恒定，这正是 4K60 需要 20–40 Mbps 的来源；而 `P1-a` 仍只到 13.55 Mbps，运动场景会糊。两者的 30fps 行为完全相同（都不变），差别只在 60fps 会话——**因此推荐值更高的一档，代价是弱机上要靠 ABR 自己降下来**。

参考 `P1-b` 的完整 60fps 结果（精确整数，已含截断）：1440p `7370 / 9876 / 22112`；3440×1440 `9904 / 13271 / 29713`；4K `16584 / 22222 / 49752`；8K 全部 `50000`。

#### 实现（在 §3.1 的 `calc_bitrate` 内加一个分支）

```rust
// pixels 与 fps_scale 均已在 §3.1 引入
if fps > 30 && pixels > 1920 * 1080 {
    let anchor = 2073.0 / (1920.0 * 1080.0);          // 1080p 预设的 bpp
    let base = (base_bitrate(w, h) as f32).max(anchor * pixels as f32);
    let f = if h264_or_non_android { 2.0 } else { 1.5 };
    // 顺序不能反：先按 fps 放大再截顶，否则 8K60 会被放大到 100 Mbps
    return (base * ratio * f * fps_scale(fps)).min(50_000.0) as u32;
}
```

#### 必须加的两道保险

1. **50 Mbps 硬上限**：8K60 不加限会算出 199 Mbps，任何编码器与链路都扛不住。上限同时保护了 `check_bitrate_range`（`libs/scrap/src/common/hwcodec.rs:285-307`，桌面平台目前**原样返回、无上限保护**）。
2. **非直连不让码率无界**：虽然 30fps 不变，但新客户端在公网非直连下仍可能请求 60fps。建议在 `min_ratio()`（`src/server/video_qos.rs:689`）旁加「`direct != true` 时 ratio 上限对应码率 ≤10 Mbps」，或让客户端在 `direct != true` 时不发 `custom_fps > 30`。后者更彻底，但需要客户端改动（新增一处 `if`，不涉协议）。

#### 验证

新增断言（与 §3.1 的单测同一模块）。注意 `fps=60` 的期望值**在 P1 落地后才会从 9551 变为 22222**，两条断言分属两个阶段，不要同时写进同一版：

| 断言 | 阶段 | 期望 |
|---|---|---|
| `calc_bitrate(3840, 2160, 0.67, true, fps=30)` | P0 起 | `4775`（回归钉子，P1 后仍须成立） |
| `calc_bitrate(3840, 2160, 0.67, true, fps=60)` | P0 阶段 | `9551` |
| `calc_bitrate(3840, 2160, 0.67, true, fps=60)` | **P1 阶段（替换上一行）** | `22222` |
| `calc_bitrate(7680, 4320, 1.5, true, fps=60)` | P1 阶段 | `50000`（触顶） |

---

### 3.4 R3b（P1）：编码器 fps 声明与 level

#### 关键澄清：编码器**不拦帧率**，但会错报

已从 hwcodec C++ 逐行确认：`ec38eba/cpp/ffmpeg_ram/ffmpeg_ram_encode.cpp:342` `frame->pts = ms;`（pts 是调用方给的真实毫秒）；`ec38eba/cpp/common/util.cpp:44-45` `c->time_base = av_make_q(1,1000); c->framerate = av_make_q(fps,1);`。

⇒ 喂 60fps **确实输出 60 帧/秒**，`framerate=30` 只影响码控建模与 SPS 时序声明。**R3b 不在 4K60 的关键路径上。**

它解决两个次要但真实的问题：

1. **SPS 声明错误**：流里写着 30fps，录制件按 30fps 解读会得到 2 倍速或时长减半。
2. **level 可能选错**：`util.cpp` 中 `set_av_codec_ctx` **没有任何 `c->level` 赋值**（全仓 hwcodec C++ 无 level setter）。H.264 4K60 需 Level 5.2（4K30 只需 5.1）；按 `framerate=30` 自动选 level 会落到 5.1，部分 QSV/VAAPI 实现若严格执行 level 约束可能出现拒绝编码或丢帧。**这是 R3b 唯一有实质风险的理由，需三平台硬件实测确认。**

#### 方案：与既有重建机制合流，但必须节流

- 触发点：`src/server/video_service.rs` 的 `while sp.ok()` 循环开头，紧跟 `check_qos(...)` 之后；比较的是 `encoder_fps`（本次 `run()` 建编码器时用的值）与 `VIDEO_QOS.lock().unwrap().encoder_fps()`（当前应当用的值）。
- 应用方式分三条路（**已核实 hwcodec 的能力不对称**）：
  - **VRAM 路径可以免重建**：hwcodec 的 `src/vram/encode.rs:129` 有 `pub fn set_framerate(&mut self, framerate: i32)`，对应 C++ `cpp/ffmpeg_vram/ffmpeg_vram_encode.cpp:548` `ffmpeg_vram_set_framerate`。**但 rustdesk 侧从未调用它**（`libs/scrap/src/common/vram.rs` 只用 `set_bitrate`）。所以 R3b 在 Windows/VRAM 上只需暴露这个已有 setter，**不必 bail SWITCH**。
  - **HWRAM 路径只能重建**：`src/ffmpeg_ram/encode.rs` 只有 `set_bitrate`，没有 `set_framerate`，C++ 侧也没有对应 FFI。要免重建就得改 hwcodec 子模块（新增 C++ + 绑定），成本显著更高 → **优先走 `bail!("SWITCH")`**。
  - `support_changing_quality()` 为真时走 `encoder.set_quality()`（此时 bitrate 需按新 fps 重算，故 `set_quality` 要能接受 fps）；为假时（vaapi，`libs/scrap/src/common/hwcodec.rs:196-198`）走 `bail!("SWITCH")`。
- **节流（关键）**：`bail!("SWITCH")` 不是特殊错误，由 `src/server/service.rs:294-330` 的 `while sp.active()` 重试循环捕获，失败后 `thread::sleep(error_timeout)`，`error_timeout` 从 `HIBERNATE_TIMEOUT = 30`（`:45`）起翻倍至 `MAX_ERROR_TIMEOUT = 1_000`（`:45`）。**一次 SWITCH 会重跑整个 `run()`**：重建 capturer、重建 encoder、重置 `static_refresh`/`first_frame`/`encoder_warmed_up`/`frame_controller`。
  ⇒ QoS 逐秒爬升期间若每次 fps 变化都 SWITCH，会连续空转 30 ms→1 s 退避，**4K60 反而跑不起来**。

**实现时采用的节流判据（比原稿的「连续 5 样本」更省，且更准）**：只在帧率**跨过 30** 时重建，并加 30 秒最短间隔。

```rust
// The encoder only takes its frame rate at construction, so a mid-session change means a restart.
// The viewer's automatic fps control adjusts every few seconds, so only a switch that crosses 30 -
// where the bitrate model changes shape - is worth one, and not on a fresh encoder.
const ENCODER_FPS_SWITCH_INTERVAL: Duration = Duration::from_secs(30);

#[inline]
fn encoder_fps_switch_due(applied: u32, wanted: u32, created_at: Instant, now: Instant) -> bool {
    // Both sides of 30 cost nothing to get wrong: up to 30 the bitrate ignores the rate, above it
    // the model scales with the rate continuously.
    let crosses_30 = |fps: u32| fps > super::video_qos::FPS;
    if applied == wanted || crosses_30(applied) == crosses_30(wanted) {
        return false;
    }
    now.saturating_duration_since(created_at) >= ENCODER_FPS_SWITCH_INTERVAL
}
```

调用点（`while sp.ok()` 循环开头，`check_qos` 之后）：

```rust
        let wanted_fps = VIDEO_QOS.lock().unwrap().encoder_fps();
        if encoder_fps_switch_due(encoder_fps, wanted_fps, encoder_created_at, Instant::now()) {
            log::info!("switch due to fps changed, {encoder_fps} -> {wanted_fps}");
            bail!("SWITCH");
        }
```

**为什么「跨 30」就够**：客户端 `fps_control` 每 3 秒下发一次 `custom_fps`（`src/client/io_loop.rs:1617-1638`），典型抖动是 27→24→27 这一类**同一侧的整数变化**。而 `fps_scale` 与 `high_rate_bitrate` 只在 `fps > 30` 后才有非 1.0 的乘子，30 以内的任何值对码率**完全等价**；30 以上码率随帧率连续变化，相差 3–10fps 的误差也远小于一次重建的代价（重建会丢第一个关键帧、重置静止帧刷新）。因此跨 30 是唯一值得付重建代价的边界，同时也把抖动风暴挡在门外，无需再引入「连续 5 样本」这类新状态。

**投入因此可以再砍一半**：VRAM（Windows 默认路径）走 setter 免重建，只有 HWRAM 与 vaapi 需要 SWITCH。也就是说 **Windows 用户的 R3b 成本主要是「暴露一个已存在的 setter + 节流逻辑」**，而不是「改 hwcodec 子模块」。原估 2–4 天可压到 **1–2 天**。

> 本次实际实现的是 HWRAM 与全部软编路径（VPX/AV1）的 `bail!("SWITCH")` 分支 + 跨 30 判据 + 30 秒间隔；VRAM 的 `set_framerate` 免重建**留作 P2 优化**（Windows 上每次跨 30 重建一次、最少间隔 30 秒，代价可接受，且有 `set_fallback_gdi` 等 Windows 专属重建路径需要一并验证）。

#### 验证

```bash
ffprobe -v error -select_streams v:0 \
  -show_entries stream=r_frame_rate,level,codec_name -of default out.h264
```

期望 `r_frame_rate=60/1`、H.264 `level=52`。

---

### 3.5 P2 重排（rev11 依据实测改写）

**实测定论先摆出来（§5.3）：4K 采集线程每帧 3.13 ms，占 16.6 ms 预算的 19%；H.265 硬编 8.77 ms，合计 11.9 ms，余量 28%。** 这推翻了初版把「全帧搬运」当成头号瓶颈的判断——`would_block_if_equal` 的整帧比较+拷贝实测只要 **1.02 ms/帧**，即使全部省掉也只回收 6% 预算。

⇒ **P2 的重心从「省采集开销」移到「确保编码器不落到软编」与「渲染最后一公里」。** 初版的 R8a/R8b/R8c 全部降为按需，不再排在 P2 之首。

| 原编号 | 新优先级 | 理由（实测） |
|---|---|---|
| **节拍器（新，rev13）** | **✅ 已实现（rev14）** | `src/server/video_service.rs` 原 `std::thread::sleep(spf - elapsed)` 在 macOS 上 16 ms 实测 20.91 ms（超调 4.91 ms），**这单独就能把 60fps 压到 47.8fps**；`capture-bench` 实测请求 60 得 47.2、请求 200（不进 sleep）得 59.4。已改为 >30fps 时用 `advance_deadline` + `sleep_until`（对齐绝对时刻、末尾自旋 6 ms），30fps 及以下路径逐字不变。见 §3.8 与 §5.3.1。 |
| **R8（a/b/c）** | **降为按需** | 采集+转换合计 3.13 ms，动它最多回收 6–19% 预算，且 R8a 有 GDI 永久降级风险（见下）。**4K60 若跑不动，先查节拍器与编码器，不是采集。** |
| **R7** | **升为 P2 第一项** | macOS 软渲染每帧 31 MB 上传（`src/flutter.rs:1210-1218`），是**客户端**侧唯一的大块开销，且改动只有一行（`src/ui_interface.rs:190-224` 默认值）。先确认 `flutter-build.yml:868` 记录的闪烁问题（rustdesk#6296）是否已修复，未确认前只作开关不改默认。 |
| **软编回落防线** | **新增，P2 第二项 → ✅ 已实现（rev15，rev16 按实测更正）** | VP9 软编 4K 实测 55 ms/帧 = 18 fps（早先记的 47.2 ms 偏乐观），**必然跑不到 30 更别说 60**。而 macOS 只提供 `hevc_videotoolbox`（无 h264，实测 `encode-bench --codec=h264` 返回 `no h264 encoder on this machine`），对端不支持 H.265 时会**静默**回落到软编。现已在建编码器后按采集尺寸写入 `fps_cap`（`software_fps_cap`：>4.5 MP → 30，否则不限），`highest_fps()` 取「观看者上限」与「编码器上限」的较小值，回落即降帧而不只是降码率。阈值来自实测台阶：4.09 MP 仍 18 ms，4.51 MP 跳到 42 ms，5.18 MP 起 55 ms。 |
| **R6（SCK）** | 保持按需 | 只有在「需要 4K60 且屏幕内容变化剧烈」的场景才需要新的采集 API；当前 CGDisplayStream 的瓶颈在编码侧。 |
| **R9/R10/R11/R12** | 保持 P3 | 见 §3.7。 |

#### R8 的原方案与实测评估（保留供按需取用）

4K BGRA 单帧 `3840*2160*4 = 33_177_600` 字节（31.64 MiB），60fps = 1.99 GB/s 的内存搬运。当前每帧有 2–3 次全帧操作：

| # | 操作 | 位置 | 实测（4K） |
|---|---|---|---|
| ① | 平台采集拷贝 | `libs/scrap/src/quartz/frame.rs:41-51`（`copy_nonoverlapping`）、`libs/scrap/src/dxgi/mod.rs:508`（`CopyResource`+`Map`） | 未单测（需录屏权限） |
| ② | 整帧 memcmp + memcpy | `libs/scrap/src/common/mod.rs:124` `would_block_if_equal` | **1.02 ms/帧** |
| ③ | libyuv 单线程转换 | `libs/scrap/src/common/convert.rs:62-88` | **2.11 ms/帧** |

- **R8a（1–2 天）：`would_block_if_equal` 改采样比较**——只比每 N 行头部（4K 用 64 行步长）。仅在 `width*height > 1920*1080` 时启用，1080p 及以下走原路径（零回归）。**实测收益上限 1.02 ms（6% 预算），性价比已不成立。**

  ⚠️ **前置风险仍在：采样误判会把 Windows 采集永久降级到 GDI。** `would_block_if_equal` 返回 `WouldBlock` 后，`src/server/video_service.rs:907-921` 的 `try_gdi` 计数 `+= 1`，超过 3 次即 `c.set_gdi()` —— **一旦降到 GDI 就不再回到 DXGI**（该路径每帧多两道全帧 CPU 搬运，`libs/scrap/src/dxgi/gdi.rs:92-166`）。而 `try_gdi` 仅在**成功取到帧**时清零（`:895-899`），静态桌面下连续 4 帧被判「相同」就会触发。⇒ **若真的要做 R8a，必须同时收窄 GDI 降级条件**；以 6% 的收益换这个风险不划算，故降为按需。
- **R8b（3–5 天）**：DXGI/Quartz 直出 NV12，跳过 BGRA 中间态。**实测给出它的收益上限：省掉 ②+③ 共 3.13 ms（19%）**，而上限不可达（平台拷贝 ① 省不掉）。风险最高、收益封顶 19%，**不推荐**。
- **R8c（2–3 天）**：libyuv 按行带分片并行。**实测 2.11 ms 是单线程的，按 8 核切 4 片理论降到 0.6 ms，回收 1.5 ms（9%）**。收益可算但有天花板，按需。
- **R7（1 行）**：见上表，升为 P2 第一项。

### 3.6 R6（P2，独立立项）：macOS ScreenCaptureKit

`libs/scrap/src/quartz/capturer.rs:50-100` 仍用 `CGDisplayStreamCreateWithDispatchQueue`（自 macOS 14 起弃用），`libs/scrap/src/quartz/config.rs:67-73` 的 `throttle: 0.0, queue_length: 3` 未设帧率上限。全仓无视频侧 `SCStream`（grep 仅命中音频与 `src/ui_interface.rs:380`）。

**务必注意一个容易误判的点**：`Cargo.toml:48` 有 `screencapturekit = ["cpal/screencapturekit"]` 这个 feature，`.github/workflows/flutter-build.yml:869` 的 mac 构建也带了 `--screencapturekit`。**但它只服务音频**（`cpal` 的 ScreenCaptureKit host，见 `src/server/audio_service.rs:185-186` 的 `is_screen_capture_kit_available()`）。视频采集侧没有任何 SCK 实现——**不要因为看到这个 feature 就以为 R6 已完成一半。**

工作量最大、不确定性最高（1–2 周）。**建议先做 §5.2 的只读基线测量（配合 §5.4 的 fps 前提），用实测帧率决定是否立项。**

---

### 3.7 R5 / R9 / R10 / R11 / R12（P3，按需）

| # | 方案 | 结论 |
|---|---|---|
| **R5** | **不改代码**。`rustdesk-liusir/apps/server/src/relay_server.rs:129-148` 已支持环境变量 `SINGLE_BANDWIDTH`（Mb/s），部署时设 `SINGLE_BANDWIDTH=60` 即可。但 `:42` `LIMIT_SPEED = 4 Mbps` 的降级（超 0.66× 上限即永久限速，`:551-566`）需一并复核，否则提到 60 后仍可能在 30 分钟后掉到 4。**口径：4K60 只承诺直连，中继不承诺** | 运维配置 + 一次降级逻辑复核 |
| **R9** | `force_keyframe` 对 hwcodec 是空实现（`libs/scrap/src/common/codec.rs:78-80` trait 注释明确「只能靠重启的编码器保持默认空操作」）。真做需改 hwcodec C++ 与 Rust 绑定（`ec38eba/src/ffmpeg_ram/encode.rs:144` 只有 `set_bitrate`），3–5 天 + 三平台验证。**仅在 P2 后确认「关键帧请求延迟」成问题才立项** | 暂缓 |
| **R10** | 能力探测只用 1280×720 / 1000 kbps（`libs/scrap/src/common/hwcodec.rs:689-699`）。可加一次 4K 探测（构造后丢弃，不进会话）。收益是避免静默劣化，成本低 | 可随 P1 带 |
| **R11** | `src/client.rs:112` `VIDEO_QUEUE_SIZE = 120`，60fps 下仅 2 秒；`src/client/io_loop.rs:1644-1656` 以 `capacity()/2` 为容忍阈值 → 1 秒即触发关键帧刷新。改为按 fps 动态定容（`fps * 3`） | 低成本，随 P0 带 |
### 3.8 节拍器（P2 第一项，rev14 已实现）

#### 问题

`src/server/video_service.rs` 主循环末尾原本是：

```rust
let elapsed = now.elapsed();
if elapsed < spf {
    std::thread::sleep(spf - elapsed);
}
```

`std::thread::sleep` 在 macOS（以及其他平台）上会**超调数毫秒**。本机 200 次平均：

| 请求 | 实际 | 超调 |
|---|---|---|
| 4 ms | 5.59 ms | +1.59 ms |
| 8 ms | 10.66 ms | +2.66 ms |
| 10 ms | 13.36 ms | +3.36 ms |
| **16 ms**（60fps 的 spf） | **20.91 ms** | **+4.91 ms** |
| 33 ms（30fps 的 spf） | 39.13 ms | +6.13 ms |

20.91 ms 对应 47.8 fps，与 `capture-bench` 实测的 **47.2 fps** 吻合。关键在于：**每次超调都会把下一个周期的起点往后推**，误差逐帧累积，永远不会被纠正。

`capture-bench` 的对照组给出确证（同一台机器、同一段动画、H.265 硬编）：

| 请求 | `--pace=sleep`（复刻服务端旧行为） | `--pace=deadline`（本节方案） |
|---|---|---|
| 30 fps | 26.5 fps | **29.7 fps** |
| 60 fps | 51.8 fps | **59.5 fps** |

而请求 200 fps 时程序根本不进入 sleep 分支，得到 **59.4 fps** —— 即流水线本身完全跟得上 60Hz 屏。

#### 改法

只在 **`encoder_fps > 30`** 时启用新的节拍器，30fps 及以下走原路径逐字不变（零回归）：

```rust
let elapsed = now.elapsed();
log::trace!("{:?} {:?}", time::Instant::now(), elapsed);
if encoder_fps <= super::video_qos::FPS {
    if elapsed < spf {
        std::thread::sleep(spf - elapsed);
    }
} else {
    next_frame_at = advance_deadline(next_frame_at, spf, time::Instant::now());
    sleep_until(next_frame_at);
}
```

两个纯函数（`src/server/video_service.rs`）：

```rust
// Next frame slot on a fixed clock. A cycle that overran its interval skips the slots that are
// already gone instead of bursting to catch up, so the frame rate degrades instead of stuttering.
fn advance_deadline(previous: time::Instant, spf: Duration, now: time::Instant) -> time::Instant {
    let mut next = previous + spf;
    while next <= now {
        next += spf;
    }
    next
}

// `sleep` wakes up several ms late on every platform we ship on, which at 60 fps costs more than
// the whole frame budget. Sleep the bulk of the wait and spin the last stretch, so the deadline is
// actually met.
fn sleep_until(deadline: time::Instant) {
    const SPIN_MARGIN: Duration = Duration::from_millis(6);
    loop {
        let Some(rest) = deadline.checked_duration_since(time::Instant::now()) else {
            return;
        };
        if rest <= SPIN_MARGIN {
            while time::Instant::now() < deadline {
                std::hint::spin_loop();
            }
            return;
        }
        std::thread::sleep(rest - SPIN_MARGIN);
    }
}
```

`next_frame_at` 在 `run()` 里随 `frame_controller` 一起初始化，跨循环迭代保持。

#### 三个设计取舍

1. **对齐绝对时刻，而不是「睡剩余时间」**。前者的误差不累积，后者每帧都重新引入一次超调。
2. **超过间隔就跳槽，不补帧**。`advance_deadline` 的 `while next <= now` 会把已经过去的时间槽整体跳过。慢周期表现为帧率下降（平滑），而不是连发两帧再停（抖动）。
3. **末尾自旋 6 ms**。实测 6 ms 余量可把 16 ms 压到 16.00 ms、33 ms 压到 33.49 ms；2 ms 余量不够（16 ms 仍是 18.49 ms）。代价是每帧约 6 ms 的空 CPU，只在 >30fps 时付出——30fps 及以下的会话完全不受影响。

#### 验证

- `cargo test --lib` **235 passed**（基线 226），新增 2 个纯函数单测：
  - `frame_clock_keeps_the_interval_and_skips_what_it_missed`：准时 → 恰好一个间隔；超时 4.3 个间隔 → 跳到最后槽位，不连发。
  - `frame_clock_is_bounded_when_the_interval_changes`：`spf` 从 33ms 降到 16ms 时，下一槽是一个新间隔之后，不产生补帧爆发。
- `cargo test --lib -- server::video_service` **22 passed**（原 20 + 2）。
- `cargo fmt -- --check` 仍 41 diffs（与动手前逐项一致）。

---

### 3.9 软编回落防线（P2 第二项，rev15 已实现）

#### 问题

macOS 只提供 `hevc_videotoolbox`（`encode-bench --codec=h264` 返回 `no h264 encoder on this machine`）。对端不支持 H.265 时会**静默**掉到 VP9 软编，而 P0/P1 的码率模型仍按客户端请求的 60fps 计算。结果是既跑不动、又占满带宽。

实测（Apple M2，VP9 软编，`examples/encode-bench.rs` 合成帧，每尺寸跑 3 次取稳定值）：

| 采集尺寸 | 像素数 | 单帧 | 可持续 fps | 上限取值 |
|---|---|---|---|---|
| 1920×1080 | 2.07 MP | 18.1–20.4 ms | 49–55 | 不限 |
| 2560×1440 | 3.68 MP | 16.6–17.0 ms | 59–60 | 不限 |
| 2560×1600 | 4.09 MP | 18.3–18.6 ms | 54–55 | 不限 |
| 2688×1680 | 4.51 MP | **41.8–42.2 ms** | **24** | **30** |
| 2880×1800 | 5.18 MP | **55.1–55.3 ms** | **18** | **30** |
| 3200×1800 | 5.76 MP | **52.7–52.8 ms** | **19** | **30** |
| 3840×2160 | 8.29 MP | **54.9–55.1 ms** | **18** | **30** |
| 4096×2160 | 8.84 MP | **43.0–43.2 ms** | **23** | **30** |

**这张表推翻了两条早先的假设**（rev16 更正，此前 §3.9 的分档表与「4K 26 fps」结论均作废）：

1. **耗时不是像素数的线性函数，而是在 4.09 MP 到 5.18 MP 之间有一个陡台阶**：4.09 MP 还是 18 ms，到 4.51 MP 就跳到 42 ms，之后一直在 43–55 ms 间徘徊，涨幅约 3 倍。8.84 MP 的 4096×2160 反而比 8.29 MP 的 3840×2160 更快，进一步说明不能按面积外推。
2. **4K 的实际速率是 18 fps，不是 26 fps**。先前测到的 47.2 ms 偏乐观，本次 3 次稳定复现 55 ms。

#### 一个必须先知道的测量前提：本机编码线程数是 1

上述所有数字都是**单线程**编码的结果。`libs/scrap/src/common/codec.rs:1009` 的 `codec_thread_num()`：

```rust
let res = ((max - loadavg) * 0.5).round();   // max = num_cpus::get() = 8
let res = res.min(max / 2);                  // = 4
let res = res.min(memory as usize / 2);      // memory 是 GB 数
```

本机 `available_memory()/1024/1024/1024 = 3`（GB）⇒ `3 / 2 = 1`，线程数被内存卡到 1，日志可见 `codec thread: 1`。正常机器上这个值会是 3–4，VP9 软编吞吐也随之高数倍。所以：

- 实测表说明的是「**最差情况**（单线程 + 低内存）」；
- 不能把这张表当成硬编码的帧率模型——线程数随负载与可用内存浮动，同一台机器前后两次测量就可能不同档。

#### 实现

三处改动，全在已有的 QoS 结构上，没有引入新的生命周期：

1. `src/server/video_qos.rs` 新增 `pub fn software_fps_cap(width, height) -> Option<u32>`：像素数 > 4.5 MP 时返回 `FPS`（30），否则 `None`。4.5 MP 取的是台阶下沿（4.51 MP 已明显变慢、4.09 MP 仍正常）。
2. `DisplayData` 加 `fps_cap: Option<u32>`，配套 `set_display_fps_cap(&str, Option<u32>)`（内部 `clamp(MIN_FPS, MAX_FPS)`）。
3. `highest_fps()` 从「只看 viewers」改为 `viewers.min(displays)`；`displays` 为空时视作 `MAX_FPS`，所以「没有软编」等价于原行为。

`src/server/video_service.rs` 在建编码器后接线：

```rust
VIDEO_QOS.lock().unwrap().set_display_fps_cap(
    &sp.name(),
    (!encoder.is_hardware())
        .then(|| super::video_qos::software_fps_cap(c.width, c.height))
        .flatten(),
);
```

#### 为什么只压到 30，而不是压到实测的 18

18 fps 是单线程异常环境下的下限，不是这台机器的正常水平；把它写死会惩罚所有多线程机器。30 是「软编不要试图超过它」的保守上限，**更低的帧率交给既有的 delay 驱动 `adjust_fps()`**：链路真的撑不住时，它本来就会按 RTT 把 `fps` 往 `MIN_FPS` 压。这样职责不重叠——尺寸决定「能不能要 60」，链路决定「实际给多少」。

#### 为什么门槛放在 4.5 MP 而不是「全压到 30」

低于台阶的 1080p/1440p 软编本来就跑得动（16–18 ms ≈ 54–60 fps）。无条件压到 30 会**把今天跑得正常的 1080p60 软编会话也拖慢**，这是净回归。只压台阶之上，既拦住 4K 的必然掉帧，又保住既有会话逐字不变。

#### 为什么不按 `codec_thread_num()` 估算吞吐

看起来很诱人（线程数已知，面积已知，可算每帧预算），但要跨模块把线程数传进 QoS，并在会话中途线程数变化时重建判断——为一条本就粗糙的估算引入新状态。台阶的确切成因也未定位（疑与 `libs/scrap/src/common/vpxcodec.rs:178-190` 的 `VP9E_SET_TILE_COLUMNS = 4` / `VP9E_SET_ROW_MT = 1` 有关，未证实）。按 AGENTS.md 的「新增状态需维护者同意」，这里只做无状态的尺寸判断。

#### 为什么门控在 `is_hardware()` 而不是配置文件

这是**能力**判断，不是偏好。同一个尺寸、同一个人，换台机器（有/无硬编）行为就该不同。做成开关会让用户在不知情时选中一个必然掉帧的组合。

#### 为什么不重建编码器

`encoder_fps()` 是 `highest_fps().max(FPS)`——软编上限只在 **>30fps** 的会话里才生效，且收集端本来就每帧读 `spf`。所以降帧通过既有的 `spf`/`fps()` 通道生效，不需要在回落瞬间重建编码器（那条路径已经由 R3b 的 `encoder_fps_switch_due` 覆盖）。

#### 验证

- `cargo test --lib video_qos` **32 passed**。相关 4 个：
  - `a_software_encoder_is_capped_once_the_frame_size_passes_what_it_sustains`：台阶两侧（3840×2160、2688×1680 → `Some(30)`；2560×1600、2560×1440、1920×1080 → `None`）。
  - `a_viewer_asking_for_more_frames_than_the_encoder_manages_gets_the_encoders_rate`：cap=26 时 `encoder_fps() == FPS`（不把 26 强推给 30 帧的会话）。
  - `a_hardware_encoder_leaves_the_viewers_rate_alone`：不设 cap → `MAX_FPS`。
  - `the_capture_interval_follows_a_software_encoders_sustainable_rate`：喂 30 轮 net-delay 让 `adjust_fps()` 收敛后，`fps() == 26`、`spf() == 38 ms`。
- 回归面：30fps 及以下路径逐字不变（`viewers` 一侧的 `.min()` 与原 `.clamp()` 等价，`displays` 为空时恒为 `MAX_FPS`；≤4.5 MP 的尺寸返回 `None`，与不设 cap 完全等价）。
- **测试陷阱**：`video_qos::tests::smoke::session()` 不注册 display，必须先 `qos.new_display(...)` 再 `set_display_fps_cap`，否则 `get_mut` 静默不命中、断言会假通过。

---

## 4. 依赖与排期

```
P0            P1             实测门                P2（rev13 重排）              P3
R1+R3a ─────► R2+R3b ─────► 4K60 直连实测 ──► 判定 ──► 节拍器 ✅（rev14）──┬── R9/R10/R11/R12
（已完成）    （已完成）      （fps 中位数？）         软编回落防线 ✅（rev15）  │   R5（运维）
              R4（可选）                                                      ─┘
                                                   R7（mac 纹理渲染）
                                                   R8a/R8b/R8c（按需）
                                                   R6（按需立项）
```

- **实测门（P1 之后，不可跳过）**：跑 §5.2 的 4K60 直连实测，拿 fps 中位数与实测码率。**若 fps 卡在 30 以下，先查 `is_hardware()` 确认是不是落到了软编**（§5.3 结论 2：VP9 软编 4K 单线程只有 18 fps），确认是硬编后再看**节拍器**（§5.3.1：`std::thread::sleep` 16 ms 实测 20.91 ms，能单独把 60fps 压到 47.8fps）——**不要先去改采集**（实测只占 19% 预算）。注意：P0/P1 都不改 `fps_cap`，所以**客户端必须先把 fps 设到 60**，否则实测会看到 30 而误判为「服务端没改好」。
- **P1 内部顺序**：R2 在前（纯公式，可立即验证），R3b 在后（跨仓库 + 节流 + 三平台实测）。R4 可随时插入，它不阻塞任何一步。
- **P2 现状（rev17）**：节拍器（rev14）与软编回落防线（rev15，rev16 更正阈值）已落地，本轮补齐耗时 trace。≤30fps 保留原节拍路径，现有单测不能替代三平台真实会话回归。其余按需项：R7（mac 纹理渲染，先验证客户端表现）→ R8c → R8a（须与 GDI 降级条件收窄一起评估）；R8b 不推荐。本机节拍对照显示 `sleep(16ms)` 约 20.91ms、deadline 方式约 16.00ms，说明节拍值得优先处理；末尾自旋会增加 CPU，正式验收需记录 CPU。转换与整帧比较/拷贝分项合计约 3.13ms，只占帧预算约 19%，不足以支持立即重写采集链路。
- **软编回落防线（rev15 实现，rev16 更正）**：`software_fps_cap(width, height)` 在像素数 > 4.5 MP 时返回 `FPS`(30)、否则 `None`；建编码器后若 `!encoder.is_hardware()` 则 `set_display_fps_cap`，有硬编则传 `None` 表示不设限；`highest_fps()` 现在取 `viewers.min(displays)`，因此回落时**帧率**跟着降，而不只是码率。注意其上限只在 30fps 以上生效路径上有意义（`encoder_fps() = highest_fps().max(FPS)`），所以「软编 30fps 保底」表现在 QoS 的 `fps()`/`spf()` 与抓帧节拍上，而非新的用户可见开关。**门槛只放在台阶之上**是为了不给今天跑得正常的 1080p/1440p 软编会话引入回归。
- **P3 全部不阻塞前方。**

粗估（单人，不含实机调优与回归）：**P0 ≈1 天**（已落地）；**P1 ≈2–5 天**（已落地，实际约 1 个工作日）；**P2 重排后 ≈3–5 天**（软编回落防线 1–2 天 + R7 半天；R8a/R8b/R8c/R6 均为按需，若全做再各加 1–5 天）；P3 合计 5–8 天。R4 若做，约半天。

**进度**：P0 与 P1 的代码已于 rev8–rev10 落地（见 §9），当前仍未提交；P2 的节拍器（rev14）、软编回落防线（rev15，rev16 更正阈值）已落地，四段耗时 trace 本轮补齐（rev17，§5.4）。真实 4K60 直连验收仍未完成；R7/R8/R6 保持按需。

实测工具已于 rev11 补齐并跑出本地分项数据（§5.3）；rev13 又用 `capture-bench` 在录屏权限已授予、全屏动画驱动的前提下补了本机采集数据（§5.3.1），发现节拍误差是一个独立瓶颈。这些数据用于定位和排优先级，完整真实会话验收仍未完成。

仍未过的是需要真实 4K@60Hz 显示器才能拿的两项——4K 下的 `fps` 中位数与实测码率（§5.2）。本机是 2940×1912@60Hz，只能测到「2.9K60」这一档。

⇒ **下一步的分岔点**：先用 `capture-bench --fps=60 --pace=deadline` 确认目标机采集能力，再完成真实直连会话采样。benchmark 达标只能验证本地采集链路，不能替代客户端 fps、实际传输码率和画质验收；运行时先查硬编状态，再按 trace 定位耗时。R7/R8/R6 仅在实测指出对应瓶颈后实施。

---

## 5. 验证方案

### 5.1 环境与构建（已验证）

```bash
export PATH="$HOME/.cargo/bin:$PATH"
export VCPKG_ROOT=/Volumes/USB-DISK/toolchains/vcpkg
cargo test --lib                         # 基线 226 → 现在 235 passed
cargo test -p scrap --lib                # 7 passed
cargo test --lib -- server::video_qos     # 基线 23 → 现在 32 passed
cargo test --lib -- server::video_service # 22 passed
cargo fmt -- --check                     # 41 diffs（基线），本次改动文件均 0 diff
cargo clippy --lib --features "flutter,hwcodec" --tests   # 新代码零告警
```

> 不设 `VCPKG_ROOT` 会报 `Could not find package in /opt/homebrew/Cellar. Make sure your homebrew and package libyuv are all installed.`（该机无 libyuv formula）。

**rev17 本轮验证**（上方历史命令的注释不代表本轮重新执行）：

- `cargo test --lib -- --skip verified_dmg`：最终代码 234 passed，0 failed，5 filtered out。
- `cargo test --lib --features hwcodec -- --skip verified_dmg`：235 passed，0 failed，5 filtered out；包含硬编配置相关测试，但不是硬件会话性能验收。
- `rustfmt --edition 2021 --config skip_children=true --check src/server/video_service.rs src/server/video_service/frame_trace.rs src/server/video_service/static_refresh.rs`：通过。`skip_children=true` 仅将检查限定到这三个文件，未自动格式化既有子模块。
- `git diff --check`：通过。递归格式检查另外发现既有 `src/server/video_service/static_refresh/error_tests.rs` 的两块格式差异（该文件未修改），本轮未重跑全仓格式差异计数。
- `verified_dmg` 五项与本轮日志钩子无关，本轮跳过；沿用上一轮结果，不能计入本轮通过项。未重复执行 `scrap` 测试，本轮未修改该库。

**本轮回归面最小化检查**：本轮仅在两个已有运行文件添加诊断钩子：`src/server/video_service.rs`（编码器上下文日志、采集/转换/编码/入队计时）和 `src/server/video_service/static_refresh.rs`（静态精修编码/入队计时）；新增实现集中在 `frame_trace.rs`。这些调用点是分清真实阶段边界和覆盖静态路径所必需的。没有改动编码结果处理、调帧/重建判据、帧 ACK、协议或渲染默认值。trace 关闭时不读取新增计时器、不求值结果标签、不取服务名；trace 开启时新增日志和计时会增加开销，需要实测对照。

本轮追加的本地测试与华为手机联调准备见 [2026-12-08 测试记录](test-4k60-rev17-2026-12-08.md)。暂未配备真实 4K@60Hz 显示器，现有分辨率联调与 4K 合成帧测试均不计作完整 4K60 验收。

### 5.2 判据

| 阶段 | 判据 | 采集方式 | 代码侧是否已达 |
|---|---|---|---|
| P0 | ① 1080p30 与 4K30 码率逐位不变（对照 §3.1 精确整数）；② **客户端 fps 设 60 后**直连 4K 客户端 fps 中位数 ≥55 | ①模型单测；②客户端帧率采样，`qos_trace` 只辅助确认 QoS 请求值 | ①已有单测；②待真实会话 |
| P1 | 4K60 Balanced 模型值：H.264 22.22 / H.265 16.67 / VP9、AV1 11.11 Mbps；记录实际码率并检查文字边缘无可辨块效应 | 模型单测 + 客户端实际接收流量/码率统计 + 截图对比；实际码率受内容和自适应影响，不能直接等同模型值 | 模型已有单测；实际码率与画质待真机 |
| P2 | 真实 4K60 单帧处理预算约 16.67 ms；CPU 不饱和 | 生产 trace（§5.4）与客户端采样联合判断 | **本地分项测量**：采集链路中的转换、比较/拷贝约 3.13 ms，H.265 硬编约 8.77 ms；分项相加不能代替生产会话验收。VP9 单线程软编约 55 ms（§5.3） |
| R3b | `ffprobe` 显示 `r_frame_rate=60/1`、`level=52` | `-show_entries stream=r_frame_rate,level` | 换档逻辑已实现并有单测；`level` 待真机 `ffprobe` |

**「代码侧已达」一列的口径**：能满足的部分已由 `cargo test` 断言（码率公式的每个整数、`encoder_fps()` 的每个边界、换档判据的每种组合），不需要真机即可判定；需要硬件与屏幕的部分（fps 中位数、画质、单帧耗时、SPS level）必须真机跑 —— **这也是 §8 第 5 条那个 benchmark 链接问题必须先解决的原因**。

⚠️ **`qos_trace` 是 `log::trace!`**（`src/server/video_qos.rs:574-581`），默认 `debug` 级看不到。取基线前必须把日志开到 `trace`，否则会误以为埋点不存在。

### 5.3 实测结果：单帧各阶段耗时（本机实测，rev10）

本机 macOS（`2940x1912 @60Hz`，非 4K 屏）上，用两个 example 直接测编码与转换的**单帧耗时**（合成帧，不依赖屏幕内容，也不需要录屏权限）：

```bash
# 编码吞吐：每帧耗时与可持续帧率
cargo run --release --example encode-bench --features hwcodec -- \
  --width=3840 --height=2160 --fps=60 --codec=h265 --frames=60
# BGRA -> I420 转换 + 等值帧比较 + 整帧拷贝
cargo run --release --example convert-bench -- --width=3840 --height=2160 --frames=60
```

**H.265 硬件编码（`hevc_videotoolbox`，每帧耗时 / 可持续帧率）：**

| 分辨率 | 每帧 | 可持续 | 4K 缩放 |
|---|---|---|---|
| 1920×1080 | 3.33 ms | 300 fps | — |
| 2560×1440 | 4.84 ms | 207 fps | 0.69× |
| **3840×2160** | **8.77 ms** | **114 fps** | 1.00× |

**VP9 软件编码（同一台机器）：**

| 分辨率 | 每帧 | 可持续 | 结论 |
|---|---|---|---|
| 1920×1080 | 18.1–20.4 ms | 49–55 fps | 已在 16.6 ms 预算边缘 |
| 2560×1440 | 16.6–17.0 ms | 59–60 fps | 同上 |
| 2560×1600 | 18.3–18.6 ms | 54–55 fps | 同上 |
| 2688×1680 | **41.8–42.2 ms** | **24 fps** | ← **台阶在此出现** |
| 2880×1800 | **55.1–55.3 ms** | **18 fps** | 60fps 不可能，30fps 也不够 |
| 3200×1800 | **52.7–52.8 ms** | **19 fps** | 同上 |
| **3840×2160** | **54.9–55.1 ms** | **18 fps** | 同上 |
| 4096×2160 | **43.0–43.2 ms** | **23 fps** | 面积更大反而更快，**不可按面积外推** |

⚠️ **以上为单线程编码**：本机 `codec_thread_num()` 返回 1（可用内存 3 GB，公式 `min(cores/2, mem/2)` 取到 1）。正常机器线程数为 3–4，吞吐可高数倍；每到一档耗时还在 43–55 ms 之间无规律跳动，说明该档受线程/tile 调度而非纯算力限制。

**BGRA → I420 转换 + 等值帧处理（`convert-bench`，单线程）：**

| 项目（4K） | 每帧 | 可持续 |
|---|---|---|
| `ARGBToI420`（libyuv） | 2.11 ms | 473 fps |
| `would_block_if_equal` 的整帧比较 + 拷贝 | 1.02 ms | 981 fps |
| **采集线程合计** | **3.13 ms** | **319 fps** |

**这三个数字直接改写了计划里的两个判断：**

1. **采集与转换都不是 4K60 的瓶颈。** 3.13 ms 对 16.6 ms 的预算是 19%，`would_block_if_equal` 的整帧比较只要 1.02 ms（原稿按「2 GB/s 带宽」估成头号问题的判断偏重了）。**4K60 的瓶颈是编码器选型，不是采集。**
2. **编码器选型是唯一的硬分水岭。** 同一台机器、同一个 4K 分辨率：H.265 硬件 8.77 ms（114 fps，余量 47%）、VP9 软件 **55 ms（18 fps，超预算 3.3 倍）**。⇒ **4K60 必须用硬件编码器**；软编路径下 4K60 无解，这也是 §7「不做」里那条「VP9/AV1 软编 4K60」从估算变成实测结论。

⚠️ **macOS 只暴露 `hevc_videotoolbox`，没有 h264**（`encode-bench --codec=h264` 返回 `no h264 encoder on this machine`）。这与 t3 的 §编码后端结论一致（macOS h264 在 hwcodec 里被注释禁用）。⇒ **Mac 受控端的 4K60 只能走 H.265**；对端必须声明支持 H.265，否则回落到 VP9 软编即掉到 18 fps（单线程实测）。

实测命令已落在仓库里（`examples/encode-bench.rs`、`examples/convert-bench.rs`），可复现。

#### 5.3.1 端到端采集实测：`capture-bench` 与「节拍误差」这个独立瓶颈（rev13）

上面的数字都是合成帧。用 `capture-bench` 在**真实屏幕变化**下跑端到端（本机 2940×1912@60Hz，全屏动画窗口驱动显示更新，H.265 硬编）：

| 请求 fps | 达到 fps | capture | convert | encode | cycle | 投递 |
|---|---|---|---|---|---|---|
| 30 | 24.8 | 3.74 ms | 3.85 ms | 1.42 ms | 9.01 ms | 4.45 Mbps |
| 60 | **47.2** | 2.43 ms | 3.00 ms | 0.81 ms | 6.24 ms | 11.84 Mbps |
| 120 | 59.7 | 1.96 ms | 2.70 ms | 0.75 ms | 5.40 ms | 22.38 Mbps |
| 200（不会 sleep） | 59.4 | 2.00 ms | 2.48 ms | 0.75 ms | 5.23 ms | 28.55 Mbps |

**这张表里最重要的一行是第 4 行**：请求 200 fps 时程序根本不进入 sleep 分支（`elapsed >= spf`），跑出 **59.4 fps**——这正好是这块屏的物理刷新率 60Hz。也就是说**流水线本身能跟上 60**，而请求 60 却只得到 47.2。

**原因：`std::thread::sleep` 在 macOS 上的超调。** 单测这条路径（`/tmp` 独立程序，200 次平均）：

| 请求 sleep | 实际耗时 | 超调 |
|---|---|---|
| 4 ms | 5.59 ms | +1.59 ms |
| 8 ms | 10.66 ms | +2.66 ms |
| 10 ms | 13.36 ms | +3.36 ms |
| **16 ms（60fps 的 spf）** | **20.91 ms** | **+4.91 ms** |
| 25 ms | 31.91 ms | +6.91 ms |
| 33 ms（30fps 的 spf） | 39.13 ms | +6.13 ms |

20.91 ms 对应 47.8 fps —— 与实测的 47.2 完全吻合。**这不是 bench 独有的问题，`src/server/video_service.rs:1032-1034` 是同一句代码**：

```rust
let elapsed = now.elapsed();
if elapsed < spf {
    std::thread::sleep(spf - elapsed);
}
```

改成「对齐绝对时刻 + 末尾自旋」可以把误差压到 0（同一台机器，4 ms → 4.00 ms，16 ms → 16.00 ms，33 ms → 33.49 ms），代价是每帧自旋 6 ms 的空 CPU。`capture-bench` 为此加了 `--pace=sleep|deadline`：

```bash
cargo run --release --example capture-bench --features hwcodec -- \
  --fps=60 --seconds=10 --codec=h265 --pace=deadline
```

**这条发现改变了 P2 的判断顺序**：如果真机实测下来 4K60 卡在 47–50 fps 而 `cycle` 只有 6 ms，那不是采集或编码慢，是**节拍器本身在丢帧**。⇒ §3.5 的排查顺序里，「节拍误差」应当排在「采集」「转换」之前，和「编码器选型」并列成为 P2 的前两项。

⚠️ 本机两次测得 `reached 0.0 fps` 是屏幕被系统锁屏（`caffeinate -u -t 2` 唤醒后截图显示登录界面）所致，`identical frames` 全满、`cycle` 记为 0，属测量环境失效，不是代码结果——**以后跑 `capture-bench` 前先确认屏幕是亮的且有画面变化**。

### 5.4 生产链路耗时 trace（rev17 已落代码）

`src/server/video_service/frame_trace.rs` 提供局部计时器；只有 `video_pipeline` target 开启 trace 时读取 `Instant`。未开启时不获取服务名、不格式化日志。主循环与 `handle_one_frame` 只加边界钩子，静态刷新路径在 `static_refresh.rs` 单独标记，不改变采集、编码、发送与错误处理语义。

启动受控端进程时设置（已运行的进程需重启后生效）：

```bash
RUST_LOG='info,video_pipeline=trace,librustdesk::server::video_qos=trace' <受控端可执行文件>
```

新增日志格式（示例值仅说明格式，不是实测结果）：

```text
video_encoder_trace stream=monitor0 width=3840 height=2160 hardware=true encoder_fps=60 config=...
video_frame_trace stream=monitor0 pts_ms=1000 stage=fetch elapsed_us=600 outcome=frame
video_frame_trace stream=monitor0 pts_ms=1000 stage=convert elapsed_us=2100 outcome=ok
video_frame_trace stream=monitor0 pts_ms=1000 stage=encode elapsed_us=8700 outcome=output
video_frame_trace stream=monitor0 pts_ms=1000 stage=send elapsed_us=50 outcome=enqueued
```

| stage | 边界与口径 |
|---|---|
| `fetch` | `c.frame(spf)` 调用，包含采集后端内部等待、比较或拷贝；`frame`、`invalid`、`would_block`、`error` 区分结果，静态桌面无新帧不能当作吞吐不足 |
| `convert` | `Frame::to(...)` 调用；纹理输入可能没有 CPU 颜色转换；失败仍先输出 `error` 再按原逻辑返回 |
| `encode` | `encoder.encode_to_message(...)` 调用，包含后端编码与消息封装；`output`、`no_output`、`error` 区分结果；覆盖新帧及既有预热重复编码 |
| `send` | `sp.send_video_frame(...)` 同步调用，包含订阅者锁与发送队列入队，**不是 socket 发完、网络耗时、ACK 或客户端显示耗时**；录像写入不计入此段 |
| `static_encode` / `static_send` | 无新画面时静态精修的独立路径，避免与动态新帧统计混合 |

日志以 `stream` 和 `pts_ms` 关联；`pts_ms` 为本次采集循环的毫秒时间戳，不是新增协议字段或全局唯一帧 ID。同一循环可能有预热重复编码、静态精修，不能假设每个时间戳恰好四行。计时在日志写入前截取，但 trace 输出本身仍会扰动总周期；正式验收需同时保留关闭 trace 的帧率/CPU 对照。

真实 4K60 采样流程：先记录物理采集尺寸、刷新率、直连状态、客户端 60fps 设置及实际编码后端；预热 10 秒后，用持续滚动文字/窗口移动等动态内容采集至少 60 秒。按阶段汇总耗时中位数和 P95，另从客户端记录 fps 中位数、实际码率及文字截图。静态桌面、`would_block` 与 `no_output` 单列，不能将服务端 QoS 目标 fps 当成客户端实收 fps；四段之和也不包含录像、截图、ACK 等其他周期开销。

### 5.5 一个容易被忽略的前提：P0 不会自己把 fps 变成 60

`fps_cap()`（`src/server/video_qos.rs:273-281`）起点是 `custom_fps.unwrap_or(FPS)`，`FPS = 30`。P0 只改码率公式，**不改 `fps_cap`**。因此：

- 若客户端没把 fps 设到 60，服务端拿到的 `fps_cap` 仍是 30，缩放因子为 1.0，**测到的码率与今天完全一样**——这不是 P0 没生效，而是会话本来就不是 60fps。
- 实测前必须先确认 `qos_trace` 里的 `fps=` 字段确实在往 60 爬，再去看码率。

同理，`fps_cap` 也受公网限制：非直连时客户端把 `custom-fps` 夹到 30（`src/client.rs:3425-3431`），所以**4K60 实测必须是直连会话**，否则永远只会看到 30。

### 5.6 回归红线（逐条确认改动前后完全一致）

1. 1080p 及以下、`fps_cap ≤ 30` 的会话，`ratio`、码率、fps 轨迹与改动前**逐位相同**。
2. 公网非直连仍夹在 30fps（`src/client.rs:3425-3431`），FPS 滑块仍隐藏（`flutter/lib/common/widgets/dialog.dart:1839`）。
3. `video_ack_required` 语义不变：原生客户端从不发 `VideoReceived`（客户端 grep 零命中），`src/server/connection.rs:1115` 的 `!conn.video_ack_required || stale` 恒真，不引入每帧等 RTT。
4. `bail!("SWITCH")` 既有触发条件（ratio 变化且不支持动态改质量、`client_record` 变化）不新增无条件分支。
5. 中继链路无承诺性改动（R5 仅运维配置）。

---

## 6. 风险

| 风险 | 触发条件 | 处置 |
|---|---|---|
| P0 后 fps 仍上不去 | 实测已排除采集与转换（合计 3.13 ms，§5.3）。剩余可能：编码器选型落到了软编（VP9 55 ms/帧）、或 `spf` 节流（`src/server/video_service.rs:1032-1034`） | **先确认实际用的是哪个编码器**（`is_hardware()`），软编下任何优化都是徒劳；确认为硬编后再看 `spf` 节流 |
| R2 的 8K 码率失控 | 8K60 不加限算出 199 Mbps | 必须有 50 Mbps 硬上限（§3.3） |
| 新客户端在公网非直连仍请求 60fps | 客户端不看 `direct` | 服务端在 `direct != true` 时压 ratio 上限；客户端侧加一处 `if` |
| R3b 的 SWITCH 空转 | QoS 逐秒爬升期间频繁重建 | §3.4 的「连续 5 样本稳定 + 30 秒间隔」节流必须先行 |
| R7 闪烁 | `flutter-build.yml:868` 记录的已知问题 | 保持默认 `"N"`，只作开关交给用户 |
| **R8a 触发 GDI 永久降级** | 采样比较误判为「相同」→ `try_gdi += 1` → 超 3 次 `c.set_gdi()`（`src/server/video_service.rs:907-921`），且 `try_gdi` 只在取到帧时清零（`:895-899`） | **必须与 R8a 同批修改降级条件**；否则静态桌面下 4 帧即掉 GDI，4K60 反而更差 |
| macOS Retina 放大采集面 | 5K/6K 屏逻辑分辨率设 4K 时 `scale=2`（`libs/scrap/src/quartz/display.rs:73-84`）→ 7680×4320、单帧 126 MB | 基线测量先确认 `display.width()` 报 3840 还是 7680。**已在本机实测确认语义**：`CGDisplayPixelsWide` 返回的是逻辑点（本机 1470），`DisplayMode.pixelWidth` 才是物理像素（2940）——所以 `width()` 的 `×scale` 逻辑是对的，4K 物理屏会正确报 3840，只有把逻辑分辨率设成 4K 的高分屏才会放大到 7680 |
| **对端不支持 H.265 时静默回落到 VP9 软编** | macOS 只提供 `hevc_videotoolbox`，无 h264（实测）；VP9 软编 4K 实测 55 ms/帧 = 18 fps（单线程） | 4K60 会话必须先协商 H.265；回落时把 `fps_cap` 一并降到软编能承受的值，而不是只降码率 |
| 编码器 level 选错 | R3b 未做或 `framerate` 仍 30 | 若实测出现拒绝编码/丢帧，R3b 升为 P0 |

---

## 7. 明确不做

- **中继链路上的 4K60**：16.78 Mbps 硬顶（`relay_server.rs:44`）+ 令牌桶只阻塞不丢包（`async-speed-limit f89f702a src/limiter.rs:40-56`）。4K60 只承诺直连。
- **VP9/AV1 软编 4K60**：**实测已定论**——本机 4K 单帧 55 ms（18 fps），是 16.6 ms 预算的 3.3 倍（§5.3）。`codec_thread_num` 上限 `min(cores/2, mem/2)`（`libs/scrap/src/common/codec.rs:977-1024`）也堵住了靠加线程翻盘的路。4K60 只走硬件编码器。
- **Web 客户端 4K60**：WebSocket 单帧 16 MiB + 逐消息拷贝，架构级限制。
- **改协议新增 fps 字段**：`custom_fps` 已够用（约束 2）。

---

## 8. 待拍板决策

1. ~~**R2 取 P1-a 还是 P1-b**（§3.3）~~ → **已定：采用 P1-b（等比）**，已于 rev9 实现。P1-a 的 13.55 Mbps 对 4K60 文字场景偏紧，而 P1-b 的弱机保护本来就由 ABR 与 `MAX_BR_MULTIPLE` 承担，不需要在码率公式里预先打折。
2. **P1 是否与 P2 合并立项**：P0 与 P1 代码均已就绪，实测若 fps 已达 55+ 且画质可接受，可直接进 P2。
3. **R6（ScreenCaptureKit）是否值得 1–2 周**：取决于 Mac 真机基线（§5.3）。
4. **R12 是否升为 P0**：若目标实机物理屏当前跑在 30Hz 省电模式，它其实是第一道门——**需在基线测量中确认 `dmDisplayFrequency` / `CGDisplayMode` 的当前值**。
5. ~~**是否要一份可直接跑的实测脚本**~~ → **已交付**（rev11）：`examples/encode-bench.rs`（编码吞吐，合成帧）、`examples/convert-bench.rs`（libyuv 转换 + 等值帧比较，无需录屏权限）、`examples/capture-bench.rs`（采集端到端，需录屏权限）。
   **绕开 macOS 链接问题的方法**：不要用 `-p scrap` 的 example（`libs/scrap/src/quartz/display.rs:74` 调用的 `BackingScaleFactor` 实现在根 crate 的 `src/platform/macos.mm:120`，`-p scrap` 只链接 `scrap` 自己 → `Undefined symbols "_BackingScaleFactor"`）。根 crate 的 examples 能链接，但需显式带 build script 产物：
   ```bash
   OUT=$(pwd)/target/release/build/rustdesk-580cbca25b4cd08a/out
   export RUSTFLAGS="-L native=$OUT -C link-arg=$OUT/libmacos.a -C link-arg=-framework -C link-arg=AppKit"
   cargo build --release --example encode-bench --features hwcodec
   ```
   少 `-framework AppKit` 会接着报 `Undefined symbols "_OBJC_CLASS_$_NSScreen"`。**这是本地构建参数，不需要改仓库代码。**
   遗留的一笔小工（可选）：把 `libs/scrap/examples/benchmark.rs` 挪进根 crate examples，或给 `libs/scrap` 补一个同名 C 实现，让 `-p scrap` 的 example 也能跑。

---

## 9. 修订记录

| 版本 | 变更 | 原因 |
|---|---|---|
| t4 初版 | 建立 P0–P3 四阶段，P0 含 R1+R3a+R4 | — |
| t4 rev2 | 修正 §3.1/§3.3 的算法顺序：fps 因子必须乘在 `factor` **之后** | 乘在之前会先改变 `base` 再触发 `factor` 重算，4K60 Balanced 会算成 7876 而非 9552 kbps |
| t4 rev3 | 把 R2 从「需拍板的回归项」改为「门控在 `fps>30` 的零回归项」 | 初版忽略了 30fps 会话因子恒为 1.0 这一事实，导致高估了推进成本与门槛 |
| t4 rev4 | **把 R4 从 P0 降级为可选**；P0 收缩为 R1+R3a | 初版称 `normal_fps=20` 封顶 60fps，但 `tests/startup.rs:21` 的既有测试已断言 cap=60/120 能到达上限；逐样本模拟也证明 `normal_fps` 只影响 3 个样本。真正的门是 `fps_cap()` 起点为 30，与 `normal_fps` 无关 |
| t4 rev4 | 修正 §3.3 代码片段的截顶顺序（先乘 fps 因子再 `.min(50_000)`） | 原顺序会先截顶再放大，8K60 算出 100 Mbps 与表中 50 Mbps 自相矛盾 |
| t4 rev4 | 补写 R6 的「音频 feature 不等于视频 SCK」警告 | `Cargo.toml:48` + `flutter-build.yml:869` 的 `--screencapturekit` 只服务 cpal 音频，易被误读为视频采集已就绪 |
| t4 rev4 | 校正 8 处行号（`convert.rs`、`util.cpp`、`message.proto`、`video_qos.rs` 若干、`ui_interface.rs`） | 逐行回读源码后发现偏移 1–5 行 |
| t4 rev5 | **把全部单测断言从「四舍五入」改为「f32 截断」精确值**（`4776→4775`、`9552→9551`、`2778→2777` 等） | `calc_bitrate` 返回 `(base * factor) as u32`，是截断而非四舍五入。按四舍五入写断言会直接测试失败 |
| t4 rev6 | **订正 R3b 的成本：VRAM 有现成 `set_framerate`，Windows 路径免重建** | hwcodec `src/vram/encode.rs:129` 与 C++ `ffmpeg_vram_encode.cpp:548` 已有该 setter，只是 rustdesk 侧从未调用。初版误以为三条路径都只能 `bail!("SWITCH")`，把成本估高了 |
| t4 rev6 | 复算脚本改为显式 f32 模拟，可直接复现断言值 | 原脚本用 Python 双精度，算出的整数与 Rust 的 f32 截断结果不一致 |
| t4 rev7 | **R8a 从「最高性价比」降为「需配套改动」，P2 顺序改为 R7→R8c→R8a→R8b**；新增 GDI 永久降级风险条目 | 采样误判会走 `WouldBlock` 分支推高 `try_gdi`，超 3 次即 `c.set_gdi()` 且不回升（`video_service.rs:907-921`，`try_gdi` 只在取到帧时清零）。单独上 R8a 在 4K 静态桌面下会把采集永久降级到 GDI，是净负收益 |
| t4 rev8（P0 已实现） | §3.1 全部落地：10 个文件 +116/−19；新增 3 个单测（`fps_scale_tests` ×2、`a_requested_frame_rate_scales_the_bitrate`）与 `src/server/video_qos/tests/encoder.rs`（4 个）；`cargo test --lib` 230 passed（基线 226） | — |
| t4 rev9（P1/R2 已实现） | §3.3 按 **P1-b（等比）**落地：新增 `codec::high_rate_bitrate(width, height, ratio, factor, fps) -> Option<u32>`（`fps<=30 \|\| pixels<=1080p` 时返回 `None`，否则 `(base * ratio * factor * fps_scale(fps)).min(50_000)`），在 `hwcodec::calc_bitrate`、`VpxEncoder::bitrate`、`AomEncoder::bitrate` 三处首部提前返回。4K60 Balanced = **22222 kbps**（H.264）/ 16666（H.265）/ 11111（VP9/AV1） | 现有「预设插值 + 低码率因子」把码率只绑在像素数上，4K 的每像素比特只有 1080p 的 43%。等比模型让每像素每秒比特回到 1080p 水平 |
| t4 rev9（P1/R3b 已实现） | §3.4 落地：`encoder_fps_switch_due(applied, wanted, created_at, now)` + `ENCODER_FPS_SWITCH_INTERVAL = 30s`，只在帧率**跨过 30** 且距编码器创建满 30 秒时 `bail!("SWITCH")`；`run()` 里 `encoder_created_at` 记录建编码器时刻。新增 2 个单测 | 原稿的「连续 5 样本 + 30 秒间隔」引入新状态且不必要：客户端 `fps_control` 每 3 秒抖动一次，但 `fps<=30` 一侧码率对帧率完全等价，跨 30 才是唯一值得付重建代价的边界 |
| t4 rev9 | 放弃 VRAM `set_framerate` 免重建，留作 P2 | Windows 上每次跨 30 重建一次、最短 30 秒间隔，代价可接受；且 `set_fallback_gdi` 等 Windows 专属重建路径需一并验证，不宜在 P1 混入 |
| t4 rev9（验证） | `cargo test --lib` **232 passed**（基线 226）；`cargo test -p scrap --lib` 7 passed；`cargo fmt -- --check` 仍 41 diffs（与动手前逐项一致，`src/server/**` 零 diff）；`git diff --stat` 10 files, +227/−19 | — |
| t4 rev10（回归面自查） | `encoder_fps()` 改为 `self.highest_fps().max(FPS)`；`src/server/video_qos/tests/encoder.rs` 相应改写并新增 `asking_for_less_than_the_default_does_not_change_what_the_encoder_gets` | rev9 的实现会让低帧率会话（24fps、自动调帧降到 10）的编码器声明从 30 变成 5–29，属于既有路径上的行为变化。加 `.max(FPS)` 后所有 ≤30fps 会话的编码器参数与今天逐位一致 |
| t4 rev10 | `libs/scrap/examples/benchmark.rs` 加 `--fps=FPS`（透传到编码器配置与取帧超时 `1000/fps` 毫秒） | 原取帧超时写死 30 ms，无法测 60fps 采集。**但该 example 在 macOS 上链接不过**（`BackingScaleFactor` 定义在根 crate 的 `src/platform/macos.mm:120`，`-p scrap` 的 example 不含它），属既有问题，已记入 §8 第 5 条 |
| t4 rev10（验证） | `cargo test --lib` **233 passed**（基线 226）；`cargo test -p scrap --lib` 7 passed；`cargo fmt -- --check` 41 diffs（与动手前一致）；`git diff --stat` 10 files, +264/−30 | — |
| t4 rev11（实测） | 新增 §5.3「实测结果：单帧各阶段耗时」，含 H.265 硬编 / VP9 软编 / BGRA→I420 转换三张表与两个可复现命令；§5.2 判据表 P2 行改为「已实测 11.9 ms」；§6 加上「对端不支持 H.265 时静默回落软编」风险、「P0 后 fps 仍上不去」的风险改为先查 `is_hardware()`；§7 的 VP9/AV1 软编 4K60 从估算改为实测结论 | 本机跑出：4K H.265 硬编 **8.77 ms/帧（114 fps）**、VP9 软编 **47.2 ms/帧（21 fps）**、BGRA→I420 **2.11 ms** + 整帧比较拷贝 **1.02 ms**（采集线程合计 3.13 ms）。**采集与转换不是瓶颈（占预算 19%），编码器选型才是唯一硬分水岭** —— 原稿把「全帧搬运」估成头号问题，实测只要 1.02 ms，判断偏重了 |
| t4 rev11（工具） | 新增 3 个 example：`examples/encode-bench.rs`、`examples/convert-bench.rs`、`examples/capture-bench.rs`；§8 第 5 条由「待拍板」改为「已交付」并写入 macOS 链接绕法 | `-p scrap` 的 example 在 macOS 上因 `BackingScaleFactor`（定义在根 crate 的 `src/platform/macos.mm:120`）链接失败，属既有问题；根 crate 的 examples 加 `libmacos.a` + `-framework AppKit` 即可跑，无需改代码 |
| t4 rev11（前提） | §5.4 埋点降级为「随 P2 落地」，§4 进度段补「实测门已过一半、分岔点在哪」 | 编码/转换耗时已可离线测得，只有 `fps` 中位数与实测码率需要真实 4K@60Hz 屏 + 录屏权限。本机 2940×1912@60Hz 且未授权录屏，两项都取不到 |
| t4 rev12（工程） | `Cargo.toml` 为 `capture-bench` / `encode-bench` 加 `[[example]] required-features = ["hwcodec"]`；三个 example 全部 `rustfmt` 通过 | 两个 bench 直接 import `scrap::hwcodec`，不带 `--features hwcodec` 时 `cargo build --examples` 会报 `unresolved import scrap::hwcodec` / `no variant HWRAM`。声明 required-features 后默认构建跳过它们，`--features hwcodec` 时正常编译。`cargo fmt -- --check` 回到 41 diffs（与动手前逐项一致） |
| t4 rev13（实测） | 新增 §5.3.1「端到端采集实测与节拍误差」：`capture-bench` 在真实屏幕变化下的四组数据（30/60/120/200 fps）+ `thread::sleep` 超调对照表；§3.5 优先级表新增「节拍器」并列为 **P2 第一项**；§4 排期图与「实测门」的排查顺序同步 | 请求 60fps 只得到 **47.2fps**，而请求 200fps（不进入 sleep 分支）得到 **59.4fps** —— 流水线本身能跟上 60，是 `std::thread::sleep(16ms)` 实测睡 **20.91ms**（超调 4.91ms）把帧率压下去的。`src/server/video_service.rs:1032-1034` 用的正是这一句。这是「已实测、确定能回收 4.91ms」的项，应当排在所有采集优化之前 |
| t4 rev13（工具） | `capture-bench` 新增 `--pace=sleep\|deadline`：`deadline` 模式对齐绝对时刻、末尾自旋 6ms，实测 4ms→4.00ms、16ms→16.00ms、33ms→33.49ms | 需要一个能区分「流水线成本」与「节拍误差」的对照组。`sleep` 模式复刻服务端现有行为作基线，`deadline` 模式给出上限 |
| t4 rev13（测量环境） | §5.3.1 补测量前提：跑 `capture-bench` 前必须确认屏幕是亮的且有画面变化 | 两次测得 `reached 0.0 fps`、`identical` 全满，事后发现是系统锁屏（`caffeinate -u -t 2` 唤醒后截图显示登录界面），属测量环境失效而非代码结果 |
| t4 rev14（P2 节拍器已实现） | §3.8 落地：`src/server/video_service.rs` 新增 `advance_deadline(previous, spf, now)` 与 `sleep_until(deadline)`（`SPIN_MARGIN = 6ms`），主循环末尾按 `encoder_fps > 30` 分叉——高于 30 走绝对时刻节拍，30 及以下保持原 `std::thread::sleep` 逐字不变；新增 2 个单测 `frame_clock_keeps_the_interval_and_skips_what_it_missed` / `frame_clock_is_bounded_when_the_interval_changes`。§3.5 优先级表改为 ✅、§5.1 测试数更新 | `thread::sleep(16ms)` 实测 20.91ms、`--pace` 对照 51.8→59.5 fps，已确证节拍误差独立造成 12 fps 损失。对齐绝对时刻让误差不累积；超间隔时跳槽而非补帧；末尾自旋 6ms 是实测最优余量（2ms 不够，16ms 仍 18.49ms） |
| t4 rev14（验证） | `cargo test --lib` **235 passed**（基线 226）；`cargo test --lib -- server::video_service` **22 passed**；`cargo test -p scrap --lib` 7 passed；`cargo fmt -- --check` 41 diffs（与动手前逐项一致，`src/server/video_service.rs` 零新增 diff） | — |
| t4 rev15（P2 软编回落防线已实现） | §3.9 新增软编回落防线：`src/server/video_qos.rs` 加 `software_fps_cap(width, height) -> Option<u32>`（≥8.0 MP→26、≥5.5 MP→48、≥5.0 MP→65、更小→`None`）、`DisplayData.fps_cap: Option<u32>`、`set_display_fps_cap(&str, Option<u32>)`，`highest_fps()` 改为 `viewers.min(displays).clamp(MIN_FPS, MAX_FPS)`；`src/server/video_service.rs` 在建编码器后按 `!encoder.is_hardware()` 写入上限；新增 `src/server/video_qos/tests/encoder.rs` 4 个单测 | 软编回落是**静默**的：macOS 只有 `hevc_videotoolbox`，对端不支持 H.265 时掉到 VP9 软编而码率模型仍按 60fps 算，结果既慢又卡。实测 M2+VP9 软编 3840×2160 只有 26 fps、3200×1800 48 fps、2880×1800 65 fps、2560×1600 80 fps —— 按尺寸给上限，才是回落时该有的行为。注意 `smoke::session()` 不注册 display，测试必须先 `new_display()` 否则静默 no-op |
| t4 rev15（验证） | `cargo build --lib` 通过（147 既有 warnings）；`cargo test --lib video_qos` **31 passed**；`cargo test --lib` **239 passed / 0 failed**（拆分：`--skip verified_dmg` 234 + `verified_dmg` 5，全程合计 23.2 s）；`cargo fmt -- --check` 中 `video_qos.rs`/`video_service.rs` 零 diff（全仓 41 处既有 diff 未变） | 合并跑时 `verified_dmg_tests` 偶发挂住 disk5 超过 20 分钟（会打印 `"disk5" ejected.`），拆分后 9.11 s 通过，与本改动无关 |
| t4 rev16（P2 软编防线按实测更正） | 复测编码吞吐，**推翻 rev15 的分档表**：`software_fps_cap` 改为「像素数 > 4.5 MP → `FPS`(30)，否则 `None`」；§3.9 重写实测表与设计理由（新增「耗时非线性、4.09→5.18 MP 有台阶」「本机 `codec_thread_num` 恒为 1」两节）；§5.3 VP9 表扩到 8 档并更新 §5.2 判据、§3.5 优先级表、§6 风险表、§7「不做」与变更记录里的旧数字；测试改名 `a_software_encoder_is_capped_once_the_frame_size_passes_what_it_sustains` | 复测（每尺寸 3 次）显示 4K 软编是 **55 ms/帧 = 18 fps** 而不是 47.2 ms/21 fps，且耗时在 4.09 MP(18 ms) 与 4.51 MP(42 ms) 之间有 3 倍台阶，8.84 MP 的 4096×2160(43 ms) 反而快于 8.29 MP 的 3840×2160(55 ms) —— 原分档表是过拟合。根因：本机可用内存 3 GB 使 `codec_thread_num()` 返回 1（`libs/scrap/src/common/codec.rs:1009`），所有数字都是单线程结果，把帧率模型写死会惩罚多线程机器，故只设 30 的保守上限，更低帧率交回既有 `adjust_fps()`。`cargo test --lib video_qos` **32 passed** |
| t4 rev17（执行计划与生产 trace） | 新增 §0 执行计划；新增 `frame_trace.rs` 和主循环、编码/入队、静态精修边界钩子，使用独立 `video_pipeline` trace target；§5.4 记录字段、阶段边界、启用方式与采样流程；修正模型码率、实际码率及本地 benchmark/真实会话验收的口径 | 优先让真实会话具备定位证据；不扩大到 R7 默认值或采集链路重写。代码验证与回归面见 §5.1，真实 4K60 直连仍未验收 |
