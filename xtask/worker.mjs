import { createRequire } from "node:module";
import { join, resolve } from "node:path";
import { createInterface } from "node:readline";
import { svelte } from "@sveltejs/vite-plugin-svelte";
import { Window } from "happy-dom";
import { createServer, createServerModuleRunner } from "vite";
import { ESModulesEvaluator } from "vite/module-runner";

for (const key of ["log", "info", "debug", "warn"]) console[key] = () => {};
const win = new Window({ url: "http://localhost/" });
for (const key of Object.getOwnPropertyNames(win)) {
	if (globalThis[key] !== undefined) continue;
	try {
		globalThis[key] = win[key];
	} catch {
		/* no-op */
	}
}

globalThis.window = globalThis;
globalThis.document = win.document;
const BufferPolyfill = createRequire(import.meta.url)("buffer/").Buffer;

const db = `
	export const db = {
		username: ${JSON.stringify(process.env.RCBS_USER)},
		personas: [],
		characters: [
			{
				type: "character",
				name: ${JSON.stringify(process.env.RCBS_CHAR)},
				nickname: "",
				chatPage: 0,
				chats: [{ message: [], scriptstate: {}, fmIndex: -1 }],
				defaultVariables: ${JSON.stringify(process.env.RCBS_DEFAULT_VARS)},
				...${process.env.RCBS_CHARACTER},
			},
		],
		globalChatVariables: ${process.env.RCBS_GLOBAL_VARS},
		templateDefaultVariables: ${JSON.stringify(process.env.RCBS_TEMPLATE_VARS)},
		...${process.env.RCBS_DB},
	};`;
const mocks = {
	"src/ts/storage/database.svelte.ts": `
		import { db } from 'virtual:rcbs-db'
		export const appVer = '1234.5.67'
		export const getCurrentCharacter = () => db.characters[0]
		export const getCurrentChat = () => db.characters[0].chats[0]
		export const getDatabase = () => db`,
	"src/ts/globalApi.svelte.ts": `
		export const aiWatermarkingLawApplies = () => false
		export const getFileSrc = () => Promise.resolve('')`,
	"src/ts/stores.svelte.ts": `
		import { writable } from 'svelte/store'
		import { db } from 'virtual:rcbs-db'
		export const DBState = { db }
		export const selIdState = { selId: 0 }
		export const selectedCharID = writable(0)`,
};

const root = resolve(".");
const mockPlugin = {
	name: "rcbs-mocks",
	enforce: "pre",
	async resolveId(source, importer, options) {
		if (source === "virtual:rcbs-db") return "\0rcbs-db";
		const resolved = await this.resolve(source, importer, {
			...options,
			skipSelf: true,
		});
		const path =
			resolved &&
			Object.keys(mocks).find((path) => resolved.id === join(root, path));
		return path ? `\0rcbs-mock:${path}` : null;
	},
	load(id) {
		if (id === "\0rcbs-db") return db;
		if (id.startsWith("\0rcbs-mock:")) return mocks[id.slice("\0rcbs-mock:".length)];
	},
};

class InteropEvaluator extends ESModulesEvaluator {
	async runExternalModule(file) {
		const mod = await import(file);
		const fallback = mod.default;
		if (
			fallback == null ||
			(typeof fallback !== "object" && typeof fallback !== "function")
		) {
			return mod;
		}
		return new Proxy(mod, {
			get: (target, key) => (key in target ? target[key] : fallback[key]),
			has: (target, key) => key in target || key in fallback,
		});
	}
}

const server = await createServer({
	configFile: false,
	root,
	logLevel: "error",
	appType: "custom",
	server: { middlewareMode: true, hmr: false, ws: false },
	plugins: [
		mockPlugin,
		svelte({ compilerOptions: { experimental: { async: true } } }),
	],
	resolve: { alias: { src: "/src" }, conditions: ["browser"] },
});

const runner = createServerModuleRunner(server.environments.ssr, {
	hmr: false,
	evaluator: new InteropEvaluator(),
});

const { risuChatParser: parse } = await runner.import(
	"/src/ts/parser/parser.svelte.ts",
);

const NodeBuffer = globalThis.Buffer;
const risuChatParser = (...args) => {
	globalThis.Buffer = BufferPolyfill;
	try {
		return parse(...args);
	} finally {
		globalThis.Buffer = NodeBuffer;
	}
};

const { db: state } = await runner.import("virtual:rcbs-db");
const globals = JSON.stringify(state.globalChatVariables);

process.stdout.write("rcbs:ready\n");
for await (const line of createInterface({ input: process.stdin })) {
	const [command, source, arg] = JSON.parse(line);
	if (command === "render") {
		state.characters[0].chats[0].scriptstate = {};
		state.globalChatVariables = JSON.parse(globals);
		process.stdout.write(`rcbs:${JSON.stringify(risuChatParser(source, arg))}\n`);
		continue;
	}
	const iters = arg;
	const start = process.hrtime.bigint();
	for (let i = iters; i > 0; i--) risuChatParser(source);
	process.stdout.write(`rcbs:${process.hrtime.bigint() - start}\n`);
}

await server.close();
