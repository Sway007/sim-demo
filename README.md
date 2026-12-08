# sim-demo

N 体引力仿真 Demo（Rust）：包含 **3D 二战海空战游戏 `ocean-aces`**、**2D 图形界面 `sim-gui`** 和命令行 `sim-demo`。仿真核心零依赖；一个"太阳 + 5 颗行星"的玩具太阳系，用 **Velocity Verlet**（辛积分器）推进，并检查能量与动量守恒。

## 物理模型（第一性原理）

- 万有引力：`a_i = Σ_j G·m_j·(r_j − r_i) / (|r_j − r_i|² + ε²)^(3/2)`（ε 为软化长度，避免近距奇点）
- 积分：Velocity Verlet —— 半步速度 → 整步位置 → 重算加速度 → 半步速度。二阶精度、时间可逆、辛结构，所以长期能量不漂移。
- 验证：总能量 `E = K + U` 相对漂移 ~1e-10；总动量 ~1e-12（初始化时扣除了质心速度）。

## 3D 二战海空战：怒海长空 Ocean Aces（ocean-aces）

驾驶一架螺旋桨舰载战斗机（蓝方）在海面上空与赤方作战。阵营和涂装都是虚构的。共 3 波：

1. 4 架战斗机；
2. 3 架带自卫炮塔的轰炸机和 3 架护航战斗机；
3. **敌军航母**（约 250 m，8 座高炮按提前量打高射炮弹，每 25 s 从甲板起飞一架战斗机）、驱逐舰和巡逻战机。

用机枪和 250 kg 炸弹击沉舰船（击沉航母 +2000）。按 V 在**驾驶舱第一人称**和**第三人称**之间切换。

```bash
cd rust && cargo run --release --bin ocean-aces
```

| 输入 | 作用 |
|---|---|
| Enter | 开始 / 下一波 |
| 鼠标 | 指向想飞去的方向，飞行辅助自动"先滚转、再拉杆" |
| W / S | 油门加 / 减；Shift 战斗应急功率（会过热） |
| A / D | 手动滚转；Q / E 方向舵 |
| 左键（按住） | 4 挺机枪（弹道受重力下坠） |
| 右键 / B | 投弹（屏幕上显示预测落点） |
| V | 切换 驾驶舱 ⇄ 第三人称 |
| Alt / 中键（第三人称） | 绕飞机自由环视；滚轮缩放 |
| [ / ] | 转向灵敏度 −/+ 10%（30%–200%，同时影响鼠标移动量和飞行辅助的滚转/拉杆力度） |
| M | 鼠标模式：锁定瞄准 ⇄ 虚拟摇杆 |
| Tab | 释放 / 锁定鼠标指针 |
| N | 静音 / 取消静音 |
| P / Esc | 暂停 |
| R | 重开本波 |

**飞行模型（第一性原理）**：

- **受力**：
  - 推力 `T = η·P / max(v, 30)`，其中 P = 1100 kW，η = 0.8；
  - 升力 `L = ½ρv²S·C_L`，C_L = 5α，α > 16° 失速；
  - 阻力系数 `C_D = 0.0165 + 0.055·C_L²`；
  - 空气密度 `ρ = 1.225·e^(−h/8500)`；
  - 重力；侧滑产生侧力。
- **侧倾从哪来**：转弯所需的向心力只能由升力的水平分量提供，所以必须倾斜机身。协调转弯满足 `R = v² / (g·tanφ)`，过载 `n = 1/cosφ`。飞行辅助先算出所需的升力方向，再把机身"上方"滚到这个方向上，所以画面里的侧倾是物理算出来的，不是预设的动画。同时，副翼、升降舵、方向舵按实际操纵量偏转，螺旋桨转速高时显示为半透明桨盘。
- **实测**（有单元测试覆盖）：
  - 海平面极速 540–620 km/h；
  - 失速约 150 km/h；
  - 400 km/h、60° 坡度时转弯半径约 726 m，与公式一致。

**模型和音效**：飞机和舰船模型全部由代码生成（`rust/src/models.rs`）。三角形数：玩家战机 2437、敌战斗机 2486、轰炸机 3469、航母 6595、驱逐舰 1584。模型带可动部件：舵面、螺旋桨、炮塔、高炮、雷达。用 `model-viewer --model player|enemy|bomber|carrier|destroyer` 可单独查看。音效也是实时合成的（`rust/src/sfx.rs`，23 种），没有任何外部资源文件。截图 / 演示模式默认静音（`--sound` 开启）；`ocean-aces --dump-sfx DIR` 可导出全部 WAV。设计细节见 `docs/GAME_DESIGN.md`。

界面为中文，字体是思源黑体（Noto Sans SC，SIL OFL 1.1）的子集 `rust/assets/fonts/NotoSansSC-UI.ttf`，编译时打包进可执行文件。新增中文界面文字后，运行 `scripts/make-ui-font.sh` 重新生成子集（需要 `pip install fonttools`），否则新字会显示为方框。

截图模式（CI 用）：`ocean-aces --demo --level K [--view chase] --frames 300 --screenshot out.png`。另外 `--scene turn|flak|bomb|kill` 可直接生成急转弯、高炮、投弹、击落四种场景的截图。

## 打包成 macOS App

在 Mac 上执行（需要 rustup；`sips`、`iconutil`、`codesign`、`hdiutil` 是 macOS 自带的）：

```bash
scripts/package-macos.sh            # 生成 dist/怒海长空.app 和 dist/OceanAces-<版本>.dmg
scripts/package-macos.sh --universal   # 同时支持 Apple Silicon 与 Intel（需先 rustup target add x86_64-apple-darwin aarch64-apple-darwin）
```

- `.app` 可直接双击运行或拖进「应用程序」；`.dmg` 打开后把 App 拖到 Applications 即可安装。
- 字体、模型、音效都编译在可执行文件里，App 包只含可执行文件、`Info.plist` 和图标（`rust/assets/icon/icon-1024.png`，由 `ocean-aces --icon` 渲染生成）。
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
./target/release/ocean-aces     # 3D 二战海空战游戏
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
  src/flight.rs          飞行模型：升力/阻力/推力、失速、鼠标瞄准飞行辅助 + 单元测试
  src/battle.rs          战斗规则：武器、炸弹、敌机 AI、航母/驱逐舰、高炮、波次、计分、演示自动驾驶 + 单元测试
  src/models.rs          程序化飞机/舰船模型（带可动部件）+ 单元测试
  src/camera.rs          驾驶舱 / 第三人称相机
  src/bin/sim-gui.rs     2D 图形界面（eframe/egui）
  src/bin/ocean-aces.rs  3D 游戏：渲染、海面天空云岛、输入、HUD、特效（macroquad，OpenGL + 自定义着色器）
  src/bin/model-viewer.rs 模型查看器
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
