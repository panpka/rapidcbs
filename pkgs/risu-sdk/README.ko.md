# @panpka/rapidcbs

[English](README.md) | 한국어

초고속 RisuAI CBS(Curly Braced Syntax) 템플릿 엔진 [RapidCBS](https://github.com/panpka/rapidcbs)의 WebAssembly + TypeScript SDK입니다.

RisuAI의 `risuChatParser`를 그대로 대체할 수 있으며, JS 래퍼와 `rcbs.wasm`(`@panpka/rapidcbs/rcbs.wasm`)을 함께 제공합니다.

## 사용법

패키지를 설치합니다:

```sh
npm install @panpka/rapidcbs
```

`initPanpkaRcbs`로 `@panpka/rapidcbs/rcbs.wasm`을 한 번 로드한 뒤 `rcbsChatParser`로 템플릿을 렌더링합니다. `initPanpkaRcbs`에는 fetch URL, `URL`, 바이트 배열 또는 컴파일된 `WebAssembly.Module`을 전달할 수 있습니다.

```ts
import {
	initPanpkaRcbs,
	type RCBSArgs,
	type RCBSHost,
	rcbsChatParser,
} from "@panpka/rapidcbs";

const host: RCBSHost<RCBSArgs> = {
	getText(key, _args) {
		if (key === "userName") return "Alice";
		if (key === "charName") return "Bob";
		return undefined;
	},
	// ... 나머지 `RCBSHost` 메서드 구현
};

await initPanpkaRcbs("/path/to/rcbs.wasm", host);

const out = rcbsChatParser("Hello {{user}}, I'm {{char}}!");
// "Hello Alice, I'm Bob!"
```

모듈이나 호스트를 교체하려면 `dropPanpkaRcbs()`로 해제한 뒤 `initPanpkaRcbs`를 다시 호출합니다. 세부 API 동작과 예외 조건은 TypeScript 선언(`src/index.ts`)에 정리되어 있습니다.

### 호스트 캐싱

채팅 변수는 WASM 내부에서 캐싱되며 이 캐시는 끌 수 없습니다. `getChatVar`는 보통 키당 한 번만 호스트를 호출하며, `setChatVar` 쓰기는 지연·병합되어 반영됩니다(렌더 종료 시뿐 아니라 렌더 도중에도 반영될 수 있습니다).

따라서 호스트는 다음 조건을 지켜야 합니다.

- `getChatVar`는 `setChatVar`로 마지막에 쓴 문자열을 반환해야 합니다.
- 렌더 중 다른 콜백이 채팅 변수를 변경하면 안 됩니다.
- `setChatVar` 호출 횟수에 의존하는 부수 효과를 두면 안 됩니다.

## 옵션

`RCBSArgs`의 모든 필드는 선택 사항이며, `args` 객체는 모든 호스트 콜백에 그대로 전달됩니다.

- `runVar`: 변수 쓰기 태그를 실행하고 출력에서 제거합니다. `rmVar`가 우선합니다.
- `rmVar`: 변수 쓰기 태그를 실행하지 않고 출력에서 제거합니다. `runVar`보다 우선합니다.
- `tokenizeAccurate`: 시간, 난수 등 비결정적 내장 태그를 결정적으로 평가합니다.
- `visualize`: UI 표시용으로 렌더링합니다(`comment`, `file`).
- `compat`: `"panpka"`(기본값) 또는 기존 CBS의 특이 동작까지 그대로 재현하는 `"compat"`([호환성 플래그](https://github.com/panpka/rapidcbs/blob/main/README.ko.md#호환성-플래그) 참고).
- `budget`: 중첩 깊이와 메모리 할당(바이트) 제한(`{ depth?, alloc? }`).

## 빌드

저장소 루트에서 실행합니다:

```sh
cargo risu-sdk
npm --prefix pkgs/risu-sdk run build
npm --prefix pkgs/risu-sdk run check
```

다른 경로의 wasm 파일을 사용하려면 `RCBS_WASM` 환경 변수를 지정합니다.

## 라이선스

[GPL-3.0-or-later](https://github.com/panpka/rapidcbs/blob/main/LICENSE.txt) 라이선스에 따라 배포됩니다.
