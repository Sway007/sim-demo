# sim-demo

N 体引力仿真 Demo（Rust）：包含 **3D 小游戏 `orbit-game`**、**2D 图形界面 `sim-gui`** 和命令行 `sim-demo`。仿真核心零依赖；一个"太阳 + 5 颗行星"的玩具太阳系，用 **Velocity Verlet**（辛积分器）推进，并检查能量与动量守恒。

## 物理模型（第一性原理）

- 万有引力：`a_i = Σ_j G·m_j·(r_j − r_i) / (|r_j − r_i|² + ε²)^(3/2)`（ε 为软化长度，避免近距奇点）
- 积分：Velocity Verlet —— 半步速度 → 整步位置 → 重算加速度 → 半步速度。二阶精度、时间可逆、辛结构，所以长期能量不漂移。
- 验证：总能量 `E = K + U` 相对漂移 ~1e-10；总动量 ~1e-12（初始化时扣除了质心速度）。

## 3D 太空射击游戏：轨道猎手 Orbit Hunter（orbit-game）

在一颗气态巨行星（克洛诺斯）和两颗卫星的**真实 N 体引力场**里驾驶战机格斗。飞船、敌机、等离子弹、鱼雷全部受引力影响——**鱼雷沿弯曲弹道飞行**，按住右键能看到预测弧线。可随时在**驾驶舱第一人称**和**第三人称**之间切换（V 键）。3 波敌人：无人机 → 多倾角无人机 → 无人机 + 重型炮艇。

```bash
cd rust && cargo run --release --bin orbit-game
```

| 输入 | 作用 |
|---|---|
| Enter | 开始 / 下一波 |
| 鼠标 | 瞄准（俯仰 / 偏航），Q / E 滚转 |
| W / S | 前进 / 后退推进 |
| A / D、Space / Ctrl | 侧向、上下推进 |
| X（按住） | 制动，回到绕最近天体的圆轨道 |
| 左键（按住） | 激光（会过热） |
| 右键 | 按住看鱼雷弹道，松开发射 |
| V | 切换 驾驶舱 ⇄ 第三人称 |
| Alt / 中键（第三人称） | 绕飞机自由环视；滚轮缩放 |
| H | 轨道姿态保持开 / 关 |
| M | 鼠标模式：锁定指针 ⇄ 虚拟摇杆 |
| Tab | 释放 / 锁定鼠标指针 |
| N | 静音 / 取消静音 |
| P / Esc | 暂停 |
| R | 重开 |

音效全部由代码实时合成（`rust/src/sfx.rs`：激光、引擎、鱼雷、爆炸、受击、警报、拾取、过关等 26 种），无音频文件；截图 / 演示模式默认静音（`--sound` 开启）。`orbit-game --dump-sfx DIR` 可把全部音效导出为 WAV。

模型全部由代码程序化生成（战机 686 个三角形、无人机 290、炮艇 536），无外部模型文件。设计细节见 `docs/GAME_DESIGN.md`。

界面为中文，字体是思源黑体（Noto Sans SC，SIL OFL 1.1）的子集 `rust/assets/fonts/NotoSansSC-UI.ttf`，编译时打包进可执行文件。新增中文界面文字后运行 `scripts/make-ui-font.sh` 重新生成子集（需要 `pip install fonttools`），否则新字会显示为方框。

截图模式（CI 用）：`orbit-game --demo --level K [--view chase] --frames 300 --screenshot out.png`

## 打包成 macOS App

在 Mac 上执行（需要 rustup；`sips`、`iconutil`、`codesign`、`hdiutil` 是 macOS 自带的）：

```bash
scripts/package-macos.sh            # 生成 dist/轨道猎手.app 和 dist/OrbitHunter-<版本>.dmg
scripts/package-macos.sh --universal   # 同时支持 Apple Silicon 与 Intel（需先 rustup target add x86_64-apple-darwin aarch64-apple-darwin）
```

- `.app` 可直接双击运行或拖进「应用程序」；`.dmg` 打开后把 App 拖到 Applications 即可安装。
- 字体、模型、音效都编译在可执行文件里，App 包只含可执行文件、`Info.plist` 和图标（`rust/assets/icon/icon-1024.png`，由 `orbit-game --icon` 渲染生成）。
- App 为本机 ad-hoc 签名：在构建它的 Mac 上直接可用；发给别人时对方首次需右键 →「打开」。要完全免提示，需要 Apple Developer ID 签名 + 公证。
- CI 每次运行都会在 Mac 上打包，产物在 `~/sim-demo-ci/run-<编号>/`。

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
./target/release/orbit-game     # 3D 太空射击游戏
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
  src/vec3.rs, sim3d.rs  3D 向量与 3D N 体世界（测试粒子）+ 单元测试
  src/arena.rs           战场：克洛诺斯 + 两颗卫星的引力系统
  src/combat.rs          游戏规则：武器、敌机 AI、波次、伤害、拾取、演示自动驾驶 + 单元测试
  src/camera.rs          驾驶舱 / 第三人称相机
  src/bin/sim-gui.rs     2D 图形界面（eframe/egui）
  src/bin/orbit-game.rs  3D 游戏：渲染、输入、HUD、模型、特效（macroquad，OpenGL + 自定义着色器）
  src/sfx.rs             音效合成（WAV 生成）+ 单元测试
  assets/fonts/          界面中文字体子集 + OFL 许可证
  assets/icon/           App 图标（1024×1024）
scripts/package-macos.sh 打包 .app / .dmg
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
