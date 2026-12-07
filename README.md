# sim-demo

N 体引力仿真 Demo（Rust）：包含 **3D 小游戏 `orbit-game`**、**2D 图形界面 `sim-gui`** 和命令行 `sim-demo`。仿真核心零依赖；一个"太阳 + 5 颗行星"的玩具太阳系，用 **Velocity Verlet**（辛积分器）推进，并检查能量与动量守恒。

## 物理模型（第一性原理）

- 万有引力：`a_i = Σ_j G·m_j·(r_j − r_i) / (|r_j − r_i|² + ε²)^(3/2)`（ε 为软化长度，避免近距奇点）
- 积分：Velocity Verlet —— 半步速度 → 整步位置 → 重算加速度 → 半步速度。二阶精度、时间可逆、辛结构，所以长期能量不漂移。
- 验证：总能量 `E = K + U` 相对漂移 ~1e-10；总动量 ~1e-12（初始化时扣除了质心速度）。

## 3D 小游戏：轨道快递员 Orbit Courier（orbit-game）

驾驶飞船在**真实 N 体引力**的 3D 太阳系里飞行（行星轨道带倾角），用轨道机动收集漂浮在轨道上的能量晶体。燃料以 Δv 计、有限，屏幕上的**预测轨迹**（会撞就标红）是规划机动的关键。3 关：First Orbit（地球轨道附近）→ Slingshot（木星附近）→ Inclination（倾斜轨道 + 近日晶体）。

```bash
cd rust && cargo run --release --bin orbit-game
```

| 键 | 作用 |
|---|---|
| Enter | 开始 / 下一关 |
| W / S、A / D | 俯仰、偏航 |
| Space（按住） | 主引擎点火 |
| Q / E | 自动对准顺行（加速）/ 逆行（减速） |
| , / . | 时间加速 1× / 2× / 4× / 8× |
| C | 追尾视角 / 星系总览 |
| 右键拖动、滚轮 | 环绕、缩放相机 |
| P / Esc | 暂停 |
| R | 重开本关 |

技巧：在轨道上顺行点火 → 对面一侧轨道升高；逆行点火 → 降低。想去倾斜轨道上的晶体，在两轨道面的交线处侧向点火。设计细节见 `docs/GAME_DESIGN.md`。

界面为中文，字体是思源黑体（Noto Sans SC，SIL OFL 1.1）的子集 `rust/assets/fonts/NotoSansSC-UI.ttf`（约 114 KB，只含界面用到的字），编译时打包进可执行文件。新增中文界面文字后运行 `scripts/make-ui-font.sh` 重新生成子集（需要 `pip install fonttools`），否则新字会显示为方框。

截图模式（CI 用）：`orbit-game --demo --level K --frames 300 --screenshot out.png`

## 2D 图形界面（sim-gui）

| 操作 | 效果 |
|---|---|
| 左键拖动（空白处） | 弹弓发射一颗新天体，拖动越长初速越大，并显示预测轨迹 |
| 右键 / 中键拖动 | 平移视图 |
| 滚轮 / 触控板捏合 | 以光标为中心缩放 |
| 空格 | 播放 / 暂停 |
| R | 重置视图 |

右侧面板：播放/暂停、单步、重置；速度（每帧物理步数）、步长 dt、尾迹长度滑块；尾迹 / 标签开关；实时统计（时间、FPS、总能量、能量漂移 |dE/E0|、动量、天体数）和能量漂移曲线。

截图模式（CI 冒烟测试用）：`sim-gui --frames 180 --screenshot out.png`。CI 的截图保存在 Mac 本地 `~/sim-demo-ci/run-<编号>/`（不上传 artifact）。

## 在 macOS 上运行

```bash
curl --proto '=https' --tlsv1.2 -sSf https://sh.rustup.rs | sh   # 已安装可跳过
cd rust
cargo build --release
cargo test --release
./target/release/orbit-game     # 3D 游戏
./target/release/sim-gui        # 2D 图形界面
./target/release/sim-demo --animate   # 命令行版
```

Apple Silicon 与 Intel Mac 均可直接构建。

## 命令行版参数

| 参数 | 默认 | 说明 |
|---|---|---|
| `--steps N` | 40000 | 积分步数 |
| `--dt DT` | 0.0005 | 时间步长 |
| `--frame-every K` | 400 | 每 K 步输出一帧（动画 / CSV） |
| `--animate` | 关 | 终端 ASCII 动画 |
| `--csv PATH` | 无 | 导出每帧各天体坐标与总能量 |

## 目录结构

```
rust/
  Cargo.toml
  src/lib.rs             库入口
  src/vec2.rs            二维向量
  src/sim.rs             受力、积分、能量/动量、初始条件 + 单元测试
  src/render.rs          ASCII 渲染
  src/main.rs            CLI（sim-demo）
  src/vec3.rs, sim3d.rs  3D 向量与 3D N 体世界（飞船为测试粒子）+ 单元测试
  src/courier.rs         游戏规则：关卡、燃料、拾取、坠毁、轨迹预测 + 单元测试
  src/bin/sim-gui.rs     2D 图形界面（eframe/egui）
  src/bin/orbit-game.rs  3D 游戏（macroquad，OpenGL + 自定义着色器）
  assets/fonts/          界面中文字体子集 + OFL 许可证
docs/GAME_DESIGN.md      3D 游戏设计文档
```

## CI：用本地 Mac 作为 self-hosted runner

`.github/workflows/ci.yml` 跑在注册到本仓库的 Mac 上（标签 `self-hosted, macOS, ARM64`），每次 push 到 `main` 或手动触发时，在 Mac 上构建、测试、运行，并对图形程序做截图冒烟测试。自托管 runner 不消耗 GitHub Actions 计费分钟。

在 Mac 上注册并启动 runner：

1. 打开 https://github.com/Sway007/sim-demo/settings/actions/runners/new ，复制 "Configure" 步骤里 `--token` 后面的值（1 小时内有效）。
2. 在本仓库目录执行：

   ```bash
   RUNNER_TOKEN=<token> ./scripts/setup-mac-runner.sh
   ```

   runner 安装在 `~/actions-runner-sim-demo`，前台运行，Ctrl+C 停止；之后再执行 `./scripts/setup-mac-runner.sh`（不需要 token）即可重新启动。
3. 在 Actions 页手动运行 **Runner hello** 确认 runner 在线，再运行 **CI (Mac runner)**。

说明：
- runner 只主动连出到 GitHub，不开放任何端口。
- 工作流不响应 `pull_request`，PR 里的代码不会自动在 Mac 上执行。
- Intel Mac 的 runner 标签是 `X64`，需要把工作流里的 `ARM64` 改成 `X64`。
