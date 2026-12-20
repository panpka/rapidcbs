import { execFileSync } from "node:child_process";
import { copyFileSync, readFileSync, rmSync, statSync } from "node:fs";
import { fileURLToPath } from "node:url";

const root = fileURLToPath(new URL("../", import.meta.url));
const wasm =
	process.env.RCBS_WASM ??
	fileURLToPath(
		new URL(
			"../../../target/wasm32-unknown-unknown/release/rcbs.wasm",
			import.meta.url,
		),
	);
const out = `${root}dist/`;

const pkg = JSON.parse(readFileSync(`${root}package.json`, "utf8")).version;
const crate = readFileSync(`${root}../../Cargo.toml`, "utf8").match(
	/^\[workspace\.package\][^[]*?^version\s*=\s*"([^"]+)"/m,
)?.[1];
if (pkg !== crate) {
	throw new Error(`package.json version ${pkg} != Cargo.toml version ${crate}`);
}

statSync(wasm);
rmSync(out, { recursive: true, force: true });
execFileSync("npx", ["--no-install", "tsc", "-p", root], { stdio: "inherit" });
copyFileSync(wasm, `${out}rcbs.wasm`);
