# RapidCBS

[English](README.md) | 한국어

Rust로 작성된 초고속 RisuAI CBS(Curly Braced Syntax) 템플릿 엔진입니다.

## 사용하는 프로젝트

| 프로젝트                                                      | 버전             | 패키지                                 | 적용 방식               |
| ------------------------------------------------------------- | ---------------- | -------------------------------------- | ----------------------- |
| [PocketRisu-Kei](https://github.com/seto-sama/PocketRisu-Kei) | v2.6.0부터       | [Risu SDK](pkgs/risu-sdk/README.ko.md) | 기본 CBS 파서           |
| [RisuAI](https://github.com/kwaroran/Risuai)                  | v2026.12.240부터 | [Risu SDK](pkgs/risu-sdk/README.ko.md) | 기본 CBS 파서           |
| [RisuBard](https://github.com/rpaddict/RisuBard)              | v1.1.7부터       | [Risu SDK](pkgs/risu-sdk/README.ko.md) | 기본 CBS 파서           |
| [RisuPost](https://github.com/skylight0331/RisuPost)          | v1.4.2부터       | [Risu SDK](pkgs/risu-sdk/README.ko.md) | 실험적 기능 (선택 사항) |
| [RisuTanium](https://github.com/yor42/RisuTanium)             | v0.1.4부터       | [Risu SDK](pkgs/risu-sdk/README.ko.md) | 기본 CBS 파서           |
| [Uimori](https://github.com/woduseh/Uimori)                   | v1.0.0부터       | [Risu SDK](pkgs/risu-sdk/README.ko.md) | 기본 CBS 파서           |

## 사용법

`Cargo.toml`에 크레이트를 추가합니다:

```sh
cargo add pka-rapidcbs
```

호스트에 `rcbs::Context`를 구현하고 `rcbs::render`로 템플릿을 렌더링합니다.

```rust
use rcbs::{Context, JsStr, Options, TextContext, render};

struct MyHost;

impl Context for MyHost {
	fn get_text(&mut self, key: TextContext) -> Option<&JsStr> {
		match key {
			TextContext::UserName => Some(JsStr::from_str("Alice")),
			TextContext::CharName => Some(JsStr::from_str("Bob")),
			_ => None,
		}
	}
	// ... 나머지 `Context` 메서드 구현
}

fn main() -> rcbs::Result<()> {
	let src = JsStr::from_str("Hello {{user}}, I'm {{char}}!");
	let out = render(src, &Options::default(), &mut MyHost)?;
	assert_eq!(out.to_string_lossy(), "Hello Alice, I'm Bob!");
	Ok(())
}
```

호스트 값이 필요한 태그마다 `Context` 메서드가 호출되므로 조회 비용을 낮게 유지하는 것이 중요합니다. 예시로 벤치마크 호스트에서 `FxHashMap` 대신 표준 SipHash `HashMap`을 사용했을 때 `plain95`가 1.51 ms에서 1.91 ms로 느려졌습니다.

## 주요 기능

- **호환성 모드**: 깔끔한 기본 모드(`CompatFlags::PANPKA`)와 원본 `risuChatParser`의 특이 동작까지 그대로 재현하는 호환 모드(`CompatFlags::COMPAT`) 간에 전환하거나, 개별 플래그를 조합할 수 있습니다([호환성 플래그](#호환성-플래그) 참고).
- **JS 호환 동작**: `JsStr` / `JsString`은 WTF-8을 통해 고립 서로게이트를 포함한 UTF-16 코드 유닛을 보존하며, JS 호환 숫자 포매팅과 JSON 배열/객체 연산을 지원합니다.
- **실행 제한**: `Budget { depth, alloc }`으로 재귀 깊이와 출력 증가량을 제한합니다.

## 벤치마크

AMD Ryzen 5 9600X(Linux x86_64, `rustc 1.100.0`, `--release`) 환경에서 전원 프로필을 `performance`로 두고(`powerprofilesctl set performance`) `CompatFlags::COMPAT` 모드로 `cargo xtask bench`를 실행해 원본 `risuChatParser`(Node.js v26.15.0)와 비교 측정한 결과입니다. 호스트는 `xtask/src/host.rs`의 인메모리 `Context`입니다. `xtask/corpus/`의 각 코퍼스는 약 2M 토큰 규모로 확장했으며, 각 실행은 워밍업 후 배치 샘플 10회의 중앙값을 취하고 표의 값은 5회 실행의 중앙값입니다.

| 템플릿      |    `rcbs` | `risuChatParser` | 속도 향상 |
| ----------- | --------: | ---------------: | --------: |
| `json`      |  10.01 ms |        235.06 ms |    23.48x |
| `plain95`   |   1.51 ms |        239.17 ms |   158.39x |
| `plain99`   | 445.97 µs |        240.72 ms |   539.77x |
| `plain999`  | 219.99 µs |        229.96 ms |  1045.32x |
| `plainonly` |  60.84 µs |        235.34 ms |  3868.18x |
| `when`      |   2.11 ms |         85.36 ms |    40.45x |

## 호환성 플래그

`CompatFlags`는 RisuAI `risuChatParser`의 특이 동작을 재현할지 여부를 제어하며, 두 가지 프리셋을 제공합니다.

- `CompatFlags::PANPKA` (기본값): 모든 플래그가 `false` — `Budget`으로 제어되는 깔끔한 동작을 사용합니다.
- `CompatFlags::COMPAT`: 모든 플래그가 `true` — `risuChatParser`의 동작을 그대로 재현합니다.

`CompatFlags`는 `#[non_exhaustive]`이므로 개별 플래그를 변경할 때는 프리셋에서 시작해 수정합니다.

```rust
use rcbs::{CompatFlags, Options};

let mut compat = CompatFlags::PANPKA;
compat.eager_when = true;
let opt = Options { compat, ..Default::default() };
```

각 플래그를 `true`로 설정하면 해당하는 `risuChatParser`의 특이 동작이 활성화됩니다.

### `stack_limit`

`#func` 및 중첩 프롬프트 호출 깊이를 20으로 제한합니다(`ERROR: Call stack limit reached`). `false`면 `Budget::depth`로만 제한합니다.

```
{{#func f}}{{#if {{equal::{{arg::1}}::0}}}}{{return::done}}{{/if}}{{call::f::{{calc::{{arg::1}}-1}}}}{{/func}}{{call::f::20}}
```

- `false`: `"done"`
- `true`: `"ERROR: Call stack limit reached"`

### `scope_limit`

열린 태그/블록의 중첩을 511 스코프로 제한하며, 그보다 깊은 태그는 닫히지 않고 `<`로 풀립니다. `false`면 별도의 스코프 제한을 두지 않습니다.

`TextContext::UserName = "Alice"`이고 `{{user}}` 앞에 닫히지 않은 `{{`가 510개 있을 때:

- `false`: `"{{Alice"`로 끝남 (`{{user}}`가 정상적으로 닫혀 평가됨)
- `true`: `"{{<user}}"`로 끝남 (511번째 태그가 닫히지 않고 `{{`가 `<`로 풀림)

### `eager_when`

`#when` 분기를 선택하기 전에 양쪽 본문을 모두 즉시 평가합니다. `false`면 지연 평가해 선택되지 않은 분기를 건너뜁니다.

```
{{#when::1}}{{settempvar::x::a}}{{:else}}{{settempvar::x::b}}{{/when}}{{tempvar::x}}
```

- `false`: `"a"` (`:else` 분기를 건너뜀)
- `true`: `"b"` (양쪽 분기가 모두 실행되어 `settempvar::x::b`가 `x`를 덮어씀)

### `eager_call`

pure 블록이나 건너뛴 블록(거짓 `#if`, `#pure` 등) 안에서도 `call::`을 확장합니다. `false`면 해당 블록 안의 `call::`을 건너뜁니다.

```
{{#func f}}hi{{/func}}{{#pure}}{{call::f}}{{/pure}}
```

- `false`: `"{{call::f}}"`
- `true`: `"hi"`

### `leak_funcs`

중첩 프롬프트 렌더링 도중 함수를 호출한 경우 내부 `#func` 정의가 호출자의 이후 중첩 프롬프트 렌더링으로 누출됩니다. `false`면 렌더링이 끝날 때 내부 정의를 버립니다.

`TextContext::Persona = "{{#func f}}hi{{/func}}{{call::f}}"`, `TextContext::Description = "{{call::f}}"`일 때:

```
{{persona}} / {{description}}
```

- `false`: `"hi / {{call::f}}"`
- `true`: `"hi / hi"`

### `leak_proto`

`tempvar`, `settempvar`, `getglobalvar`에서 `Object.prototype` 키(`__proto__`, `constructor`, `toString` 등) 누출을 재현합니다. `false`면 프로토타입 누출 없이 일반 맵 조회로 동작합니다.

```
{{tempvar::toString}}
```

- `false`: `""`
- `true`: `"function toString() { [native code] }"`

```
{{settempvar::__proto__::x}}{{tempvar::__proto__}}
```

- `false`: `"x"`
- `true`: `"[object Object]"` (`__proto__` 대입이 무시됨)

### `render_throw`

`element`나 `getglobalvar` 결과가 문자열이 아닐 때 예외를 발생시킵니다(`Error::Throw`, 중첩 렌더링에서는 바깥 태그를 복원). `false`면 비문자열 결과를 그대로 텍스트로 포매팅합니다.

```
{{element::[1, 2]::0}}
```

- `false`: `"1"`
- `true`: `Err(Error::Throw)`

`TextContext::Persona = "{{element::[1, 2]::0}}"`인 중첩 렌더링에서:

```
{{persona}}
```

- `false`: `"1"`
- `true`: `"{{persona}}"` (바깥 태그가 복원됨)

### `drop_visualize`

중첩 프롬프트 렌더링에서 `Options::visualize`를 비활성화합니다. `false`면 중첩 렌더링에도 `Options::visualize`를 그대로 전달합니다.

`Options { visualize: true, .. }`, `TextContext::Persona = "{{comment::hi}}"`일 때:

```
{{persona}}
```

- `false`: `"<div class=\"risu-comment\">hi</div>"`
- `true`: `""`

### `div_timestamp`

`{{time::...}}` 및 `{{date::...}}`의 타임스탬프 인자를 `1000`으로 나눕니다. `false`면 타임스탬프를 밀리초 값 그대로 사용합니다.

`utc_offset = 0.0` (UTC)일 때:

```
{{date::YYYY-MM-DD::1700000000000}}
```

- `false`: `"2023-11-14"`
- `true`: `"1970-01-20"` (`1700000000000 / 1000` ms)

## 라이선스

[GPL-3.0-or-later](LICENSE.txt) 라이선스에 따라 배포됩니다.
