# prime-format

The format of a flow: it reads the folder, checks every rule before anything runs and checks what each step delivers. It runs nothing; that is the work of [`src/`](../../src). The format itself is explained in [docs/FLOWS.md](../../docs/FLOWS.md).

| File | What it does |
| --- | --- |
| [`load.rs`](src/load.rs) | Reads `machine.toml`, the prompts, the rubrics and the Python files |
| [`graph.rs`](src/graph.rs) | Checks how the steps connect |
| [`types.rs`](src/types.rs) | The types of parameters, outputs and records, and the check of a value |
| [`params.rs`](src/params.rs) | The parameters of a run: given values and defaults |
| [`emit.rs`](src/emit.rs) | Checks what a step delivers |
| [`library.rs`](src/library.rs) | Finds the flows in a list of folders |
| [`machine.rs`](src/machine.rs) | The flow once it is read |

## Where it came from

It began as a copy of `pa-factory`, from [Prime Agent](https://github.com/PrimeIntellect-ai/prime-agent), by Prime Intellect, under the [MIT license](LICENSE) that stays here. Since then it follows its own path: the code is ours to change, rename and delete.

From time to time, we look at what is new there and bring by hand only what helps here. This lists the changes since the last look, at commit `e955fba0803be8450ade01644e3d8082052ae763` (December 1, 2026):

```bash
git clone --filter=blob:none https://github.com/PrimeIntellect-ai/prime-agent /tmp/prime-agent
git -C /tmp/prime-agent log --oneline e955fba0803be8450ade01644e3d8082052ae763..HEAD -- crates/pa-factory
```

After looking, change the commit above, even if nothing was brought.
