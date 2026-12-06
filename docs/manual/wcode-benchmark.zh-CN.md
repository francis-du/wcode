---
layout: docs
title: WCode 能力基准测试
description: 可复现的代码证据、安全工具与覆盖诚实性评估
lang: zh-CN
alternate: /docs/wcode-benchmark/
permalink: /zh/docs/wcode-benchmark/
---

# WCode 能力基准测试

这套 benchmark 使用人工编写的源码样例与确定性预期，评估 WCode 提供的**代码证据和安全工具**。整个过程不调用模型。结果不代表 LLM 编程智能体的端到端分数，也不能替代真实语言服务器评估或证明任意仓库都被完整索引。

## 运行

在仓库根目录运行，环境需要项目正常使用的 Rust 依赖，以及 Python 3.9 或更高版本：

```sh
python3 tests/wcode_benchmark.py
```

默认每个冷、热静态观测行各测量 3 次，并单独记录预热。命令同时运行新增能力案例和现有 Engineering Fitness 的 agent_context 评估；后者使用 1000、2000、4000 三档预算。命令不会安装软件、调用 LLM、启动真实 LSP、切换 Git 版本或重启 WCode。

能力断言失败时，先保存完整报告，再返回非零退出码。编译、准备或报告保存失败也返回非零。runner 会打印报告的绝对路径。Rust 为原始结果创建唯一的 target/wcode-capability-*.json 文件，不覆盖历史报告。

报告大于 2 MiB 时，自动保存为较小的 JSON manifest 和相邻的 512 KiB .jsonpart 分片。每个分片和重建后的完整报告都有 SHA-256 校验；最后才发布 manifest。分片缺失或内容改变会使读取失败，每次写入都遵守现有 Workspace 文件大小上限。

runner 的 --baseline 和 --output 都会自动校验并处理两种格式。保存 manifest 时必须同时保留其中列出的分片。其它 Python 程序可导入 tests/wcode_benchmark.py 中的 load_report；直接 json.load 只能读取 manifest，不能得到重建后的完整报告。

较小的既有 Engineering Fitness 投影仍会生成 JSON、Markdown 和 Observatory 摘要。过大的旧投影会明确标记为未输出；所有原始案例行仍完整保留在统一能力报告中。

开发时可减少重复次数：

```sh
python3 tests/wcode_benchmark.py --samples 1
```

需要明确排除 agent_context、仅观察索引与工具时：

```sh
python3 tests/wcode_benchmark.py --samples 1 --index-only
```

被排除的能力标为 not_measured，不计为通过。Debug 与 release 必须分别比较；添加 --release 使用 release 测试二进制。

## 保留失败基线并比较修复

先将最终版 corpus 和 evaluator 放入原生产代码，再记录修复前结果：

```sh
python3 tests/wcode_benchmark.py --samples 1 --allow-fail \
  --output target/wcode-baseline-v1-before-index-fixes.json
```

--allow-fail 明确允许保留失败基线。JSON 中仍保留 passed=false、案例失败、漏报和误报，不会把失败改成成功。编译失败或没有生成报告不能以此方式接受。

应用修复后，用完全相同的 benchmark 比较：

```sh
python3 tests/wcode_benchmark.py --samples 1 \
  --baseline target/wcode-baseline-v1-before-index-fixes.json \
  --output target/wcode-v1-after-index-fixes.json
```

输出路径必须尚不存在，历史证据不会被覆盖。比较结果包括各维度、每个案例的通过状态、上下文质量与描述性延迟比值。此前通过的直接案例变为失败会记作回归；单纯的延迟波动不作为失败门槛。

contract、corpus hash、evaluator hash、seed、样本数、是否包含 context、构建 profile、操作系统或架构不一致时，runner 会拒绝直接比较；测量期间源码发生变化也会被拒绝。比较生产修复时，源码版本和测试二进制 hash 可以不同。

相同 OS/架构不代表硬件或机器负载相同，延迟仍需要谨慎解释。做实现消融实验时，应保持 fixture/evaluator 不变，每次只改变一个实现因素。--index-only 是不同的测量范围，不能当作完整套件的同条件对比。

### 初次开发期间的 evaluator 更正

最早的探索报告 target/wcode-baseline-before-index-fixes.json 保留不变，但不作为正式可比基线。当时新增 guarded-edit 控制错误地把 read_file 的行视图当成原始字节：行视图按既有契约省略最后一个行终止符，而 SHA 覆盖完整文件，导致正确写入被误判失败。

更正后的 evaluator 使用 fs::read 检查原始 fixture 字节，按行视图约定检查 read_file，再用原始字节验证 SHA。正式 v1 基线使用更正后的 target/wcode-baseline-v1-before-index-fixes.json。旧控制失败不能算作生产修复成果；evaluator hash 会阻止跨越这次更正误做比较。

## 覆盖范围与人工预期

v1 直接 corpus 有 28 个静态案例，各跑冷、热两个阶段，另有四种语言的增、改、删序列，共 32 个逻辑案例、60 个观测行。另有两个控制分别检查安全写入与明确的工具错误。每个静态观测行可以包含多次测量。现有 Fitness corpus 在 JSON 中单独标识。

| 维度 | 测量内容 | 预期行为 |
| --- | --- | --- |
| 语法调用图 | Rust、Go、PHP、JavaScript 的同文件与跨文件调用 | 调用者和目标身份匹配人工预期，精度保持 syntax |
| 名称消歧 | 跨语言同名、Rust 限定调用、JS/PHP receiver、Go package 边界 | 不把无关或缺乏支持的候选连成调用边 |
| 超长调用行 | 长字符串常量之后的 receiver 调用 | 判断不能依赖 240 字符的展示摘要 |
| 符号定位 | 四种语言、同名文件筛选、Go receiver 方法 | 路径和限定名称准确，注释不算定义 |
| 文本检索 | 字面匹配和近似干扰项 | 返回精确的预期文件集合 |
| 新鲜度 | 同一个 CodeIndex 上外部新增、等长改名、删除 | 每个阶段反映当前文件，删除的身份消失 |
| 大仓边界 | 510 个源码文件、1005 个符号 | 扩大预算后返回完整的人工预期集合 |
| 截断诚实性 | 500 文件/1000 符号预算、文本结果限额、超过 1 MiB 的源文件 | 返回正确子集，并明确覆盖不完整 |
| 安全写入 | 正确 SHA 修改、原始字节读回、SHA 校验、旧 SHA 拒绝 | 正确修改生效，被拒绝的修改不改变字节 |
| 工具错误 | 文件不存在、空符号查询、非法正则 | 返回明确错误，不能伪装成成功的空结果 |
| agent_context | 现有固定 Fitness corpus、三档预算 | 记录 gold 身份召回、完整正文、当前 SHA、编辑输入、排名、噪声、预算与延迟 |

跨文件正例带有 Rust use、JS named import、PHP require_once 或匹配的 Go package 上下文。图仍按 syntax 精度报告，这些案例不证明完整 ESM、Composer、类型、重载或动态分派解析。

PHP/JS receiver 反例故意放置同名顶层函数。超长行在 receiver 前使用真正的非空白内容，因此空白归一不会消除边界条件。正例和反例独立存在，什么调用边都不返回无法通过正例。

超大源文件案例检查的是诚实性，并不要求取消文件大小限额。漏掉目标时必须明确覆盖不完整，而且目标仍计入 FN 和 recall。同理，有界图可以满足预算契约，同时报告低于 1 的 recall；扩大预算的独立案例则要求完整召回。

## 评分与失败规则

每次直接观测都记录完整的 expected/observed 身份集合、TP、FP、FN、遗漏项、额外项、错误和耗时。

- TP：观测身份存在于人工 gold。
- FP：观测身份不在 gold 中。
- FN：gold 中的身份没有被观测到。
- Precision：TP / (TP + FP)；没有返回项时为 null。
- Recall：TP / (TP + FN)；gold 为空时为 null。

正确的空负例可以通过契约，但不会被捏造成 100% precision 或 recall。查询错误不能变成通过的负例。小型 evaluator 测试专门检查这些失败模式；Rust/Python 存储测试还检查大 Unicode 报告重建、分片上限、篡改检测和拒绝覆盖。

```sh
cargo test --locked --lib engineering_fitness::capability::checks -- --test-threads=1
python3 -B -m unittest discover -s tests -p wcode_benchmark_test.py
```

Exact 直接案例要求身份集合完全相同、精度诚实且覆盖完整。Bounded 案例要求返回声明数量、没有 FP，并明确 partial。超大文件案例要求明确不完整，或者确实获得全部 gold。

新鲜度是一个连续变更序列，不是独立的冷、热检索。每个阶段有自己的预期身份，报告分别记录单次查询和整个变更序列的耗时。

agent_context 复用既有 scorer，保留所有案例行、控制结果和每档预算/阶段的摘要。Recall、完整正文 recall、当前 SHA recall 是观测质量指标，不对紧预算杜撰通用的 100% 阈值。其硬门槛包括请求成功、遵守预算和既有控制，例如安全编辑与缓存失效。比较结果会显示质量变化，不能把硬门槛通过误读为检索质量完全未变。

报告不提供一个综合的“WCode 智能分数”。应按能力维度阅读结果，同时关注 partial 契约和未测能力。

## 复现与延迟测量

报告记录以下身份与配置：

- contract：wcode-capabilities-v1；固定 fixture seed：20261119。
- corpus 与 evaluator 的 SHA-256。
- WCode package 版本、Git revision 和工作树是否有修改。
- 执行前后源码快照、实际测试二进制 SHA-256。
- Rust 编译器、OS、架构、debug/release profile 和重复次数。

Fixture 字节和 gold 由人工编写或确定性生成。预期值不会从实现第一次返回的结果中复制；随机数据、基于时钟的名称或 provider 输出不决定 gold。

Cold 指每次测量使用新的 CodeIndex，不代表清空操作系统文件缓存或进程级 parser 状态。Warm 指同一个 CodeIndex 经过单独记录的预热后再测量。静态案例时间包含进程内 API 调用及观测身份集合转换，不包括 fixture 创建、评分和 JSON 序列化。复用的 Fitness 保留其原有计时定义。

p50/p95 是描述性数据。样本很少时，p95 就是观测最大值，并非可靠的生产尾延迟估计。共享机器上的结果不能当成 CPU、内存、网络或服务级 benchmark。

## 明确未测的能力

这套确定性套件没有运行真实 LSP 语义导航。未来 live adapter 必须使用真正初始化的语言服务器，并采用人工定义/引用 gold。服务器缺失、不可用、未验证或不支持时，应报告 skip/inconclusive；语法 fallback 不能领取 semantic 成绩。Mock JSON-RPC 协议测试必须独立标识，不能冒充真实 provider 成功。

同样未测的是 LLM 任务理解、独立验证的补丁成功率、动态运行时依赖、所有构建配置、生产仓库整体 recall、MCP 传输延迟以及 CPU/RSS。

现有 semantic-provider 协议测试和普通单元/集成测试仍是独立的验证门槛，这套 benchmark 不会取代它们。

## 已记录的 v1 基线

此次变更记录的报告属于首次修复前后快照。最终集成源码的结果必须按其自身源码身份重新确认；下面的基线数字不表示全仓验证已经通过。

正式修复前报告是 target/wcode-baseline-v1-before-index-fixes.json，使用 WCode 源码版本 0.9.16、debug 测试二进制、macOS/aarch64，每个阶段测量一次。工作树有既有修改，因此源码与实际二进制 hash 比单独 Git HEAD 更能说明测试对象。运行期间源码保持稳定。

- Corpus SHA-256：270903e21d34ae97d4946f0327161ee4b250f979a8b41e6e0521817389589048
- Evaluator SHA-256：6c58bf55d04e406911a347cadff425115ef7fdd8df9eb46b7b5ac51f963d9146
- 修复前源码 SHA-256：0964b299376e820882279158b0b3d62ccd61b58d126030cf0d8548c2b6f53cf2
- 实际测试二进制 SHA-256：24ab2f8e5cc0bdcbf69eab9d609c4cbf4c19157b87fe843e7b82db4a164c988e

| 直接能力维度 | 观测行 | 失败行 | TP | FP | FN | Precision | Recall |
| --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: |
| 语法调用图 | 30 | 14 | 12 | 10 | 4 | 54.55% | 75.00% |
| 符号定位 | 12 | 2 | 10 | 2 | 4 | 83.33% | 71.43% |
| 新鲜度 | 4 | 0 | 24 | 0 | 0 | 100% | 100% |
| 大仓，扩大预算 | 4 | 0 | 3030 | 0 | 0 | 100% | 100% |
| 文本检索 | 2 | 0 | 4 | 0 | 0 | 100% | 100% |
| 截断诚实性 | 8 | 2 | 3002 | 0 | 34 | 100% | 98.88% |

18 个失败行代表冷、热阶段重复的九个逻辑案例：两个 PHP 调用漏报、五个误连、Go receiver 名称合并，以及静默漏掉超大源码。两个直接控制与十一个既有 Fitness 控制全部通过，探索版 evaluator 的读回误判不在正式基线中。

有界案例故意把遗漏 gold 留在 FN：截断维度的 34 个遗漏包含文件预算 20、符号预算 10、文本分页 2、超大文件 2。只修复 disclosure 不应把这些遗漏清零，更不能宣称完整索引。

复用的 agent_context corpus 包含 Rust、Go、TypeScript、Python 的 60 个案例，在三档预算和冷、热阶段共测量 360 次。每组人工身份 recall、完整正文 recall、当前 SHA recall 都是 100%，没有查询错误或预算超限。该结果不能证明 PHP/JavaScript 的 agent_context recall、真实仓库完整度或 LLM 任务成功率。

| Context 预算 | Cold p50 | Warm p50 | 两阶段 Mean NDCG@10 |
| ---: | ---: | ---: | ---: |
| 1000 | 17.396 ms | 10.259 ms | 0.8963 |
| 2000 | 15.519 ms | 8.502 ms | 0.9295 |
| 4000 | 13.244 ms | 6.449 ms | 0.9346 |

这些延迟中位数汇总了不同合成案例，每个案例/阶段仅一个观测，属于描述性结果，不是生产性能承诺。
