// The compiler sees TypeScript. Only the original component can say what was written and where.
const path = require('node:path')

// The converter's CommonJS implementation takes the TypeScript API as an argument.
// All its other imports are fixed here, including those of the project's own copy.
const packages = {
    svelte2tsx: ['svelte2tsx/dist/common.js', '2fa4396cb8463c9f4b1ec66bcdb95134f8d854eb87e17c2c6083b124e3603e46'],
    'svelte/compiler': ['svelte/compiler/index.js', '4e348169904eea98ff5b226063e0d456b90fcee54464e9ab3d8041b53038e754'],
    'dedent-js': ['dedent-js/lib/index.js', 'eda3bf8e67149947671510c86daf8084b84338d061a5028a99c74598d28ff325'],
    scule: ['scule/dist/index.cjs', '7eb91603d68d7a7fae4e98a6959ccdff5e6e427838a5533b8433a532d05eea9e'],
}

module.exports = function (lookup, ours, component) {
    function tools(folder) {
        function load(key) {
            if (key === 'path') return path
            const [file, hash] = packages[key]
            const found = lookup(folder, file, [hash], load)
            if (!found) throw Error(key + ' missing or changed. Run sh deploy/build.sh')
            return found
        }
        return { ...load('svelte2tsx'), parse: load('svelte/compiler').parse }
    }
    let converter
    function prepare(ts, config, host) {
        const { options, fileNames } = config
        options.allowNonTsExtensions = true
        const get = host.getSourceFile
        host.getSourceFile = (file, language, ...rest) => {
            if (!file.endsWith('.svelte') || !ours(file)) return get(file, language, ...rest)
            const text = host.readFile(file)
            if (text === undefined) return
            converter ??= tools(path.dirname(file))
            const original = convert(ts, converter, text, file)
            const sf = ts.createSourceFile(file, original.code, language, true, ts.ScriptKind.TS)
            sf.svelte = original
            return sf
        }
        // For an import of X.svelte TypeScript looks for X.d.svelte.ts, also through paths
        // and re-exports. Give it the component at that step, keeping its real name throughout.
        const files = { ...host, fileExists: file => {
            const source = component(file)
            return source && ours(source) || host.fileExists(file)
        } }
        const cache = ts.createModuleResolutionCache(host.getCurrentDirectory(), host.getCanonicalFileName, options)
        host.resolveModuleNameLiterals = (imports, file, ref, opts, sf) => imports.map(spec => {
            const mode = ts.getModeForUsageLocation(sf, spec, opts)
            const result = ts.resolveModuleName(spec.text, file, opts, files, cache, ref, mode)
            const target = result.resolvedModule
            const source = target && component(target.resolvedFileName)
            if (!source || !ours(source)) return result
            return { ...result, resolvedModule: { ...target, resolvedFileName: source, extension: ts.Extension.Ts } }
        })
        return [...fileNames, path.join(__dirname, 'svelte2tsx/svelte-shims-v4.d.ts')]
    }
    return { prepare }
}

function convert(ts, { svelte2tsx, parse }, text, filename) {
    let tree, result
    try {
        tree = parse(text, { modern: true })
        result = svelte2tsx(text, { filename, typescript: ts, isTsFile: 'infer', generateSpanMapping: true })
    } catch {
        // While an edit is incomplete the last good reading still counts, also for importers.
        return { code: 'export {}', broken: true }
    }
    const snippets = new Map()
    const calls = new Set()
    function visit(node) {
        if (!node || typeof node !== 'object') return
        if (node.type === 'SnippetBlock') snippets.set(node.expression.start, node)
        if (['CallExpression', 'NewExpression', 'TaggedTemplateExpression', 'ImportExpression'].includes(node.type)) {
            calls.add(node.start)
        }
        for (const [key, child] of Object.entries(node)) {
            if (key !== 'loc' && key !== 'metadata') visit(child)
        }
    }
    visit(tree)
    // Verbatim spans alone. A nearest source-map entry can point at a real tag for a
    // call inserted by the converter. Both the spans and TypeScript count UTF-16 units.
    const positions = new Int32Array(result.code.length).fill(-1)
    for (const [start, length, original, , kind] of result.spanMappings) {
        if (kind === 0) {
            for (let i = 0; i < length; i++) positions[start + i] = original + i
        }
    }
    const starts = ts.computeLineStarts(text)
    const line = pos => ts.computeLineOfPosition(starts, pos) + 1
    const position = node => positions[node.getStart()]
    const module = tree.module
    const inModule = node => module && position(node) >= module.start && position(node) < module.end
    function store(node, variable) {
        if (!node.text.startsWith('$') || !variable || !ts.isVariableDeclaration(variable) ||
            variable.getSourceFile() !== node.getSourceFile() || position(variable) >= 0 ||
            !variable.initializer || !ts.isCallExpression(variable.initializer)) return
        const arg = variable.initializer.arguments[0]
        if (arg && ts.isIdentifier(arg) && node.text === '$' + arg.text) return arg
    }
    function extent(at, node) {
        const start = position(at)
        const snippet = snippets.get(start)
        if (snippet) {
            const head = text.slice(snippet.start, snippet.body.nodes[0]?.start ?? snippet.end)
            return { first: line(snippet.start), last: line(snippet.end - 1), head }
        }
        const end = positions[node.end - 1]
        if (start < 0 || end < start) return
        const body = node.body && position(node.body)
        return { first: line(start), last: line(end), head: text.slice(start, body >= start ? body : end + 1) }
    }
    const length = text.trimEnd().length
    return { code: result.code, position, line, extent, calls, store, inModule, last: length && line(length - 1) }
}
