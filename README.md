# sim-demo

零依赖的 2D N 体引力仿真 Demo，提供 **C++17（CMake）** 和 **Rust（Cargo）** 两个等价实现。一个"太阳 + 5 颗行星"的玩具太阳系，用 **Velocity Verlet**（辛积分器）推进，并检查能量与动量守恒。两个版本使用相同的初始条件和算法，输出逐位一致。

## 物理模型（第一性原理）

- 万有引力：`a_i = Σ_j G·m_j·(r_j − r_i) / (|r_j − r_i|² + ε²)^(3/2)`（ε 为软化长度，避免近距奇点）
- 积分：Velocity Verlet —— 半步速度 → 整步位置 → 重算加速度 → 半步速度。二阶精度、时间可逆、辛结构，所以长期能量不漂移。
- 验证：总能量 `E = K + U` 相对漂移 ~1e-10；总动量 ~1e-12（初始化时扣除了质心速度）。

## 在 macOS 上运行

### C++ 版本

```bash
xcode-select --install          # 提供 Apple Clang（已安装可跳过）
brew install cmake              # 或从 cmake.org 安装
cd cpp
cmake -S . -B build -DCMAKE_BUILD_TYPE=Release
cmake --build build -j
ctest --test-dir build --output-on-failure
./build/sim-demo --animate
```

### Rust 版本

```bash
curl --proto '=https' --tlsv1.2 -sSf https://sh.rustup.rs | sh   # 已安装可跳过
cd rust
cargo build --release
cargo test --release
./target/release/sim-demo --animate
```

Apple Silicon 与 Intel Mac 均可直接构建。

## 参数（两个版本相同）

| 参数 | 默认 | 说明 |
|---|---|---|
| `--steps N` | 40000 | 积分步数 |
| `--dt DT` | 0.0005 | 时间步长 |
| `--frame-every K` | 400 | 每 K 步输出一帧（动画 / CSV） |
| `--animate` | 关 | 终端 ASCII 动画 |
| `--csv PATH` | 无 | 导出每帧各天体坐标与总能量 |

## 目录结构

```
cpp/
  CMakeLists.txt
  src/vec2.hpp           二维向量
  src/sim.hpp|cpp        受力、积分、能量/动量、初始条件
  src/render.hpp|cpp     ASCII 渲染
  src/main.cpp           CLI
  tests/test_sim.cpp     单元测试（ctest）
rust/
  Cargo.toml
  src/{vec2,sim,render,main}.rs   同上，测试在 sim.rs 内
```

## CI：用本地 Mac 作为 self-hosted runner

`.github/workflows/ci.yml` 跑在注册到本仓库的 Mac 上（标签 `self-hosted, macOS, ARM64`），每次 push 到 `main` 或手动触发时，在 Mac 上构建、测试、运行 C++ 和 Rust 两个版本。自托管 runner 不消耗 GitHub Actions 计费分钟。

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
