# ADR-008: YAML Output

**Status:** Proposed (2026-12-15); the owner decides after reading the measurements below
**Date:** 2026-12-15
**Author:** Claude Opus 5.5 (AI assistant, under the maintainer's direction)

---

## Context

Ref prints compact (minified) JSON: one object per page or file, one per line when there are several.
LLM agents are its first users, so the owner asked whether YAML would serve them better, as the only format, with no JSON option, to keep the tool slim.
The question was raised from claims heard in a voice conversation: that models read YAML slightly better than JSON for nested data, and that YAML takes about a quarter fewer tokens.
This ADR records what the evidence says, what Ref's own output measures, and the decision.

## Findings

Only sources that were opened and read are cited.

### Reading accuracy

- improvingagents.com, "Which Nested Data Format Do LLMs Understand Best?" (2025-10-14, vendor blog): 1,000 questions on synthetic data nested 6 to 7 levels, three small models.
  YAML scored highest for GPT-5 Nano (62.1% against JSON's 50.3%) and Gemini 2.5 Flash Lite (51.9% against 43.1%); Llama 3.2 3B scored higher with JSON (52.7% against 49.1%).
  The JSON shown is indented, not minified.
  <https://www.improvingagents.com/blog/best-nested-data-format>
- He et al., "Does Prompt Formatting Have Any Impact on LLM Performance?" (arXiv 2411.10541, 2024): the format of the whole prompt template, on GPT-3.5 and GPT-4.
  On one financial extraction task YAML beat JSON by 0.8 points for GPT-4-32k and 3.0 for GPT-4-1106, and lost by 3.8 and 9.2 for GPT-3.5; the authors conclude that no format is best everywhere.
  <https://arxiv.org/abs/2411.10541>
- McMillan, "Structured Context Engineering for File-Native Agentic Systems" (arXiv 2602.05447, 2026): 11 models, 9,649 trials; the format had no significant effect on accuracy (p = 0.484), and the model's ability mattered far more.
  <https://arxiv.org/abs/2602.05447>
- TOON's benchmark (toon-format/toon README, undated, a vendor's own): YAML 70.1%, minified JSON 69.0%, indented JSON 71.4%, each within about ±2.9 points, so within noise.
  <https://github.com/toon-format/toon>
- Thomas, "Comparing Structured Data Formats for LLMs" (2025-10-12, personal blog): with DeepSeek V3 and minified JSON as the baseline, YAML did worst.
  <https://nathom.github.io/llm-data-formats>

The evidence for better reading is weak and mixed: the strongest result is one vendor blog on three small models, and the larger study finds no effect.

### Tokens

Every published saving for YAML is against indented JSON (19% to 29% fewer tokens).
The two sources that also measured minified JSON found YAML about 20% larger than it (TOON's tables; Thomas).
Ref prints minified JSON.

### Ref's own output, measured

Real output of Ref 1.12.0 (release build, 2026-12-15), converted to block-style YAML with PyYAML (`allow_unicode`, keys in order, no line wrapping), counted with OpenAI's `o200k_base` tokenizer; `cl100k_base` gives the same picture.
Claude's tokenizer was not available to the session, so these are a proxy.

| Output | JSON tokens | YAML tokens | YAML against JSON |
| --- | ---: | ---: | ---: |
| `ref fetch` Wikipedia, "Rust (programming language)" | 13,691 | 13,871 | +1.3% |
| `ref fetch` The Rust Book, chapter 4.1 | 6,338 | 6,362 | +0.4% |
| `ref fetch` github.com/serde-rs/serde | 1,182 | 1,241 | +5.0% |
| `ref fetch` Hacker News front page | 2,848 | 2,956 | +3.8% |
| `ref fetch` RFC 9110 | 1,286 | 1,299 | +1.0% |
| `ref pdf` arXiv 2411.10541 | 17,344 | 18,053 | +4.1% |
| `ref pdf` tests/fixtures/report.pdf | 308 | 369 | +19.8% |
| `ref check-links README.md` | 607 | 683 | +12.5% |
| **All eight** | **43,604** | **44,834** | **+2.8%** |

Multi-line text written as YAML literal blocks (`|`) gives the same total (+2.8%).
Against indented JSON, which Ref does not print, YAML is 5.9% smaller.
Ref's output is mostly prose in a few fields, so either format's own marks are a small share; YAML's indentation and list dashes cost slightly more than JSON's braces and quotes.

### What else weighs

- JSON is what MCP, tool calls and most agent code speak; an agent that wants a field from YAML needs a YAML parser.
- YAML has traps a reader or parser can fall into: plain `no`, `on`, `yes` read as booleans under YAML 1.1, `1.10` read as a number, `#` starting a comment, meaning carried by indentation.
- Ref's YAML library today, `serde_yaml` 0.9 (used for `references.yaml`), was archived by its author in 2024 and is unmaintained; a switch means moving to a maintained fork.

## Decision

Proposed: Ref prints YAML only, in its next major version (2.0.0), for every command and every MCP tool result, with no JSON option.
The owner chose this for one format and a slim tool; the measurements above do not support it on tokens (+2.8%) and give only weak, mixed support on reading.
The owner confirms or withdraws this decision before the first implementation item starts; if withdrawn, this ADR is marked Rejected and Ref keeps compact JSON.

## The breaking change

- **CLI:** `fetch`, `pdf`, `check-links`, `scan`, `verify-refs`, `refresh-data` and `init` print YAML on standard output.
  Several pages become one YAML stream, each page a document starting with `---`, in place of one JSON object per line.
  Progress and errors stay on standard error, unchanged.
- **MCP (`ref mcp`):** each tool's text result is YAML.
  The protocol itself stays JSON-RPC 2.0, as MCP requires; only the text Ref puts in a result changes.
- **`--help`:** every mention of JSON in the commands' help and the MCP tools' descriptions changes.
- **`schemas/`:** `references.v1.schema.json` describes `references.yaml`, which is already YAML; JSON Schema validates YAML too, so it stays.
  No schema of the output exists today.
- **README, `docs/mcp-integration.md`, CHANGELOG:** examples and wording change.
- **Outside the repository:** mollendorff.ai, the GitHub description and any post that says "compact JSON" or "clean JSON".
- **Consumers:** any script or agent that parses Ref's output as JSON breaks, and must parse YAML.
  2.0.0's CHANGELOG says so first, with the way to convert back (`yq -o=json`).

## YAML safety rules

The output must read back as exactly the data Ref meant, under YAML 1.1 and 1.2 parsers alike.

1. **A maintained serializer**, a fork of `serde_yaml` with recent releases and no open advisory, chosen in the first item; the same one reads `references.yaml`.
2. **Every string is safe as written:** a string that a YAML 1.1 or 1.2 parser could read as anything else (`yes`, `no`, `on`, `off`, `y`, `n`, `true`, `false`, `null`, `~`, a number, a date, a version such as `1.10`, empty) or that starts or contains characters with meaning (a colon or `#` next to a space, a leading `-`, `?`, `[`, `{`, `&`, `*`, `!`, `|`, `>`, `'`, `"`, `%`, `@`, a backtick) is quoted.
3. **Multi-line text** is a literal block (`|`) when it has no tabs, carriage returns or trailing spaces on a line, and double-quoted with escapes otherwise.
4. **No anchors, aliases or tags**, and no flow style for lists of records.
5. **UTF-8**, characters as they are, not escaped.
6. **Tested by round trip:** every test that checks output parses it back with a YAML 1.2 parser and compares it with the data, and the test set includes each risky string of rule 2 and text from real pages (code blocks, tables in Markdown, `#` and `:` in prose).

## Work

The switch is split into items in `.asimov/roadmap.yaml` (goals starting `YAML_`), each with the model and effort it needs, so that no pull request does it all at once.
