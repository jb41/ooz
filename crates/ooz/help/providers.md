# Model providers

A model is named `provider/name`: the first segment is the provider, the rest is the model's name at that provider.
`--model` on `ooz create` picks the model a node runs with; `ooz fork --model` swaps it for the copies;
`defaults.model` in `ooz.toml` is used when neither says.

```sh
ooz create --model openrouter/deepseek/deepseek-v4.1-flash-1017 --label a
ooz fork a -n 2 --model openrouter/qwen/qwen3.8-27b --why "same moment, another model"
```

Every model call from a machine goes to the ooz proxy with the session token. The proxy swaps the token for the
provider's key, sends the call to the provider's URL with the route's model name, records the call and its cost, and
stops the session when its budget is spent. The key never enters a machine or a record. The same rules hold for
every provider: the proxy drops `provider_specific_fields`, which LiteLLM (inside mini-swe-agent) adds to earlier
assistant messages; and when a provider rejects a call (400 or 422) naming a non-standard message field (Groq and
Cerebras reject `reasoning_content`, which others use to continue the model's reasoning), the proxy sends the call
again once without that field and, if that one goes through, leaves the field out of later calls to that provider
(one line in the proxy log).

## Built in

| provider | URL | key variable in `.env` | what for |
|---|---|---|---|
| `openrouter` | `https://openrouter.ai/api/v1` | `OPENROUTER_API_KEY` | every model, routing between hosts; reports each call's cost |
| `openai` | `https://api.openai.com/v1` | `OPENAI_API_KEY` | OpenAI's models |
| `anthropic` | `https://api.anthropic.com/v1` | `ANTHROPIC_API_KEY` | Claude through Anthropic's own Messages API: prompt caching, thinking; no cost in the answers, so it needs `[prices]` (below) |
| `together` | `https://api.together.xyz/v1` | `TOGETHER_API_KEY` | open-weight models |
| `hf` | `https://router.huggingface.co/v1` | `HF_TOKEN` | Hugging Face Inference Providers: one key, many hosts, no markup; `model:cheapest`, `model:fastest`; reports each call's cost |
| `deepseek` | `https://api.deepseek.com` | `DEEPSEEK_API_KEY` | DeepSeek from DeepSeek; half price off-peak |
| `deepinfra` | `https://api.deepinfra.com/v1/openai` | `DEEPINFRA_API_KEY` | low prices for DeepSeek, GLM, Kimi, Llama; reports each call's cost |
| `fireworks` | `https://api.fireworks.ai/inference/v1` | `FIREWORKS_API_KEY` | a wide open-weight catalog |
| `chutes` | `https://llm.chutes.ai/v1` | `CHUTES_API_KEY` | cheap Kimi and GLM |
| `groq` | `https://api.groq.com/openai/v1` | `GROQ_API_KEY` | fast gpt-oss |
| `cerebras` | `https://api.cerebras.ai/v1` | `CEREBRAS_API_KEY` | fast gpt-oss and Qwen |
| `moonshot` | `https://api.moonshot.ai/v1` | `MOONSHOT_API_KEY` | Kimi from Moonshot |
| `zai` | `https://api.z.ai/api/paas/v4` | `ZAI_API_KEY` | GLM from Z.ai |
| `gemini` | `https://generativelanguage.googleapis.com/v1beta/openai` | `GEMINI_API_KEY` | Gemini, through Google's OpenAI-compatible endpoint |
| `xai` | `https://api.x.ai/v1` | `XAI_API_KEY` | Grok; reports each call's cost |
| `ollama`, `vllm`, `llamacpp`, `lmstudio` | `http://localhost:11434/v1`, `:8000/v1`, `:8080/v1`, `:1234/v1` | none | a model on your computer |

`ooz provider ls` prints this list with the providers your `ooz.toml` adds, whether each key is set and where (a
variable exported in your shell wins over `.env`, as in docker compose), and how its cost is known. A built-in provider needs only its key in `.env` next to `ooz.toml`:

```sh
echo 'GROQ_API_KEY=gsk_…' >> .env      # no restart: the proxy reads .env again when a key is missing
ooz provider ls
ooz create --model groq/openai/gpt-oss-120b --label fast
```

## Check a provider: `ooz provider test`

`ooz provider test provider/model` sends the two calls a session starts with, shaped exactly as the proxy shapes them
(model name, `params`, dropped fields), with the key from `.env`: a streamed call that should answer with a tool call,
then the tool's result, which the answer should use. It prints status, time, tokens, cost and the host that served
each call, and exits 1 on a problem. Cents per run; no daemon, machine or session needed.

```sh
ooz provider test openrouter/deepseek/deepseek-v4.1-flash-1017
ooz provider test groq/openai/gpt-oss-120b --json
```

## Another provider: `[providers.NAME]`

Any endpoint that speaks OpenAI Chat Completions (`POST <url>/chat/completions`) works. Add a table, put its key in
`.env`, use `--model NAME/<model name at that provider>`.

```toml
[providers.groq]
url = "https://api.groq.com/openai/v1"
key_env = "GROQ_API_KEY"

[providers.deepinfra]
url = "https://api.deepinfra.com/v1/openai"
key_env = "DEEPINFRA_API_KEY"

[providers.fireworks]
url = "https://api.fireworks.ai/inference/v1"
key_env = "FIREWORKS_API_KEY"
```

Check the provider's docs for its current URL and model names. Keys:

| key | default | what |
|---|---|---|
| `url` | required | the base URL; the proxy appends `/chat/completions` (`/messages` for `anthropic-messages`) |
| `key_env` | `""` | the variable in `.env` that holds the key; `""` = no key (allowed only for `http://127.0.0.1…` and `http://localhost…`) |
| `api` | `"openai-chat"` | the format the provider speaks: `openai-chat`, or `anthropic-messages` (Anthropic's Messages API, as the built-in `anthropic`) |
| `params` | `{}` | fields added to every request body when the harness did not set them |

A `[providers.NAME]` with a built-in name replaces the built-in one.

A router that also speaks Messages is a provider of its own with `api = "anthropic-messages"`. Claude Code's calls
then go through it as they are ("API formats" below), and the answers carry the cost and the host that served the
call:

```toml
[providers.or-messages]               # OpenRouter's Messages endpoint; then --model or-messages/<name>
url = "https://openrouter.ai/api/v1"
key_env = "OPENROUTER_API_KEY"
api = "anthropic-messages"
```

## A model on your computer

llama.cpp (`llama-server`), vLLM, Ollama and LM Studio serve the same API. The proxy runs on your computer, so
`127.0.0.1` here is your computer even when the machines run in Docker or E2B.

```toml
[providers.local]
url = "http://127.0.0.1:8080/v1"      # llama-server; Ollama: http://127.0.0.1:11434/v1, vLLM: http://127.0.0.1:8000/v1
key_env = ""
```

```sh
ooz create --model local/qwen3-8b --label local-1
```

## Routing and other request fields: `params`

`params` goes into every request body. The main use is OpenRouter's provider routing: which upstream endpoints may
serve the model, in which order, and whether others may stand in. Make a second provider for the same URL with its
own routing, and pick it per node:

```toml
[providers.or-pinned]
url = "https://openrouter.ai/api/v1"
key_env = "OPENROUTER_API_KEY"
params = { provider = { order = ["deepinfra", "groq"], allow_fallbacks = false } }
```

```sh
ooz create --model or-pinned/openai/gpt-oss-120b --label pinned
```

Each call record keeps the host that served it (`ooz show <entry>`, `served.provider`). The node stores the
resolved route (provider, URL, model name, name of the key variable, params), never the key.

When a route pins hosts (`provider.only` or `provider.order`) and a call is served by another one, ooz says so in
three places: one line in the proxy log at the first such call of a session
(`session 3f1a9c: served by Wafer, outside the pin [deepinfra/fp8, relace/fp4]`), `outside pin` in the result line
of `ooz run` / `ooz wait`, and `served by Wafer 28 calls (outside the pin deepinfra/fp8, relace/fp4)` in
`ooz show <session>`. A call cannot be stopped after the fact (it is answered and paid), so for experiments where the
host matters:

- use `only` with `allow_fallbacks = false`; OpenRouter then answers 404 naming the setting that removed an endpoint
  instead of routing elsewhere (an account's data policy setting can exclude a model's own host);
- endpoint tags such as `deepinfra/fp8` or `relace/fp4` work in `order` and `only`, to pin the quantization too;
- `ooz provider test` shows which host served each call before you start a swarm. In our November 2026 races one host
  broke gpt-oss-120b tool-call JSON in 82 of 710 calls (12%) and no other host did.

```toml
[providers.ds-pinned]
url = "https://openrouter.ai/api/v1"
key_env = "OPENROUTER_API_KEY"
params = { provider = { only = ["deepinfra/fp8", "relace/fp4"], allow_fallbacks = false } }
```

## Budget and cost

`--budget` (default `limits.budget`, $0.50) caps the model spend of one session, `--calls` (default `limits.calls`,
300) the number of its model calls. When a session's budget or call limit is spent, the proxy answers 402 and the
daemon stops the session and freezes it into a node.

Where the cost of a call comes from:

1. The response: OpenRouter and Hugging Face send `usage.cost` with every call, DeepInfra `usage.estimated_cost`,
   xAI `usage.cost_in_usd_ticks`. The proxy reads them in Chat answers and in Messages answers alike, whole or
   streamed, so OpenRouter's Messages endpoint (below) needs no `[prices]` either.
2. Otherwise `[prices]` in `ooz.toml`: tokens × price, by `provider/model` exactly as in `--model`, in USD per 1M
   tokens. `cached_input` is the price of input tokens the provider served from its cache (default: `input`);
   `cache_write` the price of input tokens written to it, which Anthropic counts apart (default: 1.25 × `input`,
   Anthropic's price for its 5-minute cache).
3. Otherwise nothing, and the budget could not stop a session. `ooz run` and `ooz fork` then refuse to start it,
   say which price to add, and point at `--no-budget`: a session started with it has no budget (`ooz ps` shows
   `none`), and only the call limit (`--calls`) and `--timeout` stop it. `ooz create` warns when it makes such a node.
   Local servers (`localhost`, `127.0.0.1`) count as free.

```sh
ooz run a --no-budget                  # a model with no cost in its answers and no [prices] entry, knowingly
```

```toml
[prices]
"deepinfra/deepseek-ai/DeepSeek-V4-Flash" = { input = 0.09, output = 0.18 }
"groq/openai/gpt-oss-120b" = { input = 0.15, output = 0.60 }
"deepseek/deepseek-chat" = { input = 0.30, output = 1.20, cached_input = 0.03 }
"anthropic/claude-sonnet-5-5" = { input = 2.0, output = 10.0, cached_input = 0.10, cache_write = 2.5 }
```

Prices are not built into ooz: they change, and the provider's price page is the truth. The proxy reads `[prices]`
again when it meets a model without a price, so a price added while `ooz up` runs counts from the next call. The
cost and where it came from (`cost_from`: provider, prices or none) are kept on each recorded call
(`ooz show <entry>`). `ooz provider ls` shows for each provider whether its cost is reported or priced.

## Calls of a world without internet

The machines of a world made with `internet = false` (`ooz help recipes`) reach only the daemon and the proxy. The
model's provider still has internet, and a call can ask it to use it for the agent. For such a session the proxy
leaves those parts out before the call goes to the provider, whichever format the harness speaks, and says so once
in its log (`ooz logs proxy`: "its world has no internet, so … was left out of its calls"). The call record shows
the call as it was sent.

| left out | examples |
|---|---|
| tools the provider runs that reach the internet | OpenRouter's `openrouter:web_search`, Anthropic's `web_search_…` and `web_fetch_…`, Moonshot's `$web_search`; on an OpenAI Chat provider every tool that is not a `function` (or `custom`) tool |
| fields that turn a provider's search on | OpenRouter's `plugins` entry `web` (other plugins stay), `web_search_options`, xAI's `search_parameters` |
| remote MCP servers the provider would call | Anthropic's `mcp_servers` and its `mcp_toolset` tool |
| content the provider would download | a picture, a PDF or a file given as an `http(s)` URL (`image_url`, `file`, a Messages `source` of type `url`); the model gets a line of text that says it was not loaded. Content sent whole (base64, `data:` URLs) stays |

What stays: every tool the harness runs itself (its functions, Anthropic's bash, text editor, memory and computer
use tools) and what a provider runs without the internet (Anthropic's code execution sandbox, its tool search). On
a Messages provider a tool type the proxy does not know is left out too, so a new tool that reaches the internet is
closed until ooz knows it; the log line names it.

Two things this does not close. A model that searches by itself, such as an OpenRouter name ending in `:online` or
a Perplexity model: the model is the route, which you choose with `--model` and a call cannot change. And what the
model already knows.

## API formats

Harnesses speak to the proxy in OpenAI Chat (`/v1/chat/completions`, most of them), in Anthropic's Messages
(`/v1/messages` and `/v1/messages/count_tokens`, Claude Code) or in OpenAI's Responses API (`/v1/responses`, Codex
CLI), and providers speak OpenAI Chat or Messages (`api`). The proxy translates where they differ, both ways and
streamed:

- a Chat harness on an `anthropic-messages` provider: its requests become Messages with prompt caching (the system
  prompt and the growing conversation), `temperature`, `top_p` and `top_k` are left out (the newest Claude models
  refuse other values), a forced tool choice becomes `auto` (refused by them too), `reasoning_effort` becomes
  `output_config.effort`; the answers come back as Chat, without thinking blocks (a Chat harness cannot send them
  back, and the API accepts a history without them);
- a Messages harness on an `anthropic-messages` provider: the call goes through as it is (the route's model name and
  key put in, the harness's `anthropic-beta` header kept), so nothing is lost;
- a Messages harness on an OpenAI Chat provider: turned into Chat and back (Anthropic's own server tools are left
  out), so Claude Code runs on any model; token counts are then an estimate;
- a Responses harness on any provider: turned into Chat (and on to Messages for Claude) and back. Stateless: the
  whole conversation comes with every request (`store: false`, as Codex sends it), and a request that points at a
  stored one (`previous_response_id`) gets a 400. Reasoning items from earlier turns are left out (their encrypted
  content is for OpenAI's servers only), and so are hosted tools (web search); freeform tools become function tools
  with one string argument.

Every call is recorded as an OpenAI Chat conversation, whichever formats it went through.

## When a call fails

| the harness sees | why | fix |
|---|---|---|
| 401 `upstream_key_missing`, "X is not set on the proxy" | the key variable is not in `.env` | add it to `.env`; the proxy reads `.env` again on the next call, no restart |
| 401 `invalid_api_key`, "unknown or expired session token" | the session ended; tokens die with their session | – |
| 402 `budget_exceeded` | the session spent its budget or its model calls | a larger `--budget` or `--calls` on the next run |
| 502 `upstream_unreachable` | the provider's URL does not answer | check `url` |
| 4xx/5xx from the provider | passed through as the provider sent it | the proxy log (`ooz logs proxy`) shows the first 300 characters |

`ooz create` refuses an unknown provider before anything starts: add `[providers.NAME]` or use a built-in one.
