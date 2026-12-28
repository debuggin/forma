// TypeScript and JavaScript. A source is one unit. All those of one project share a type checker.
const fs = require('node:fs')
const path = require('node:path')
const { createHash } = require('node:crypto')
const { execFileSync } = require('node:child_process')

const slash = file => file.replaceAll('\\', '/')
const sum = bytes => createHash('sha256').update(bytes).digest('hex')
const source = file => /\.[cm]?[jt]s$|\.[jt]sx$|\.svelte$/.test(file)
const componentFile = file => file.endsWith('.d.svelte.ts') && file.slice(0, -'.d.svelte.ts'.length) + '.svelte'
const packages = file => file.split('/').includes('node_modules')
const oneLine = text => text.replace(/[\r\n\t]/g, ' ')

function argument(key) {
    const at = process.argv.indexOf('--' + key)
    if (at < 0 || !process.argv[at + 1]) throw Error('--' + key + ' is missing')
    return slash(path.resolve(process.argv[at + 1]))
}

// A repository can put anything in a package. Load the very bytes checked against a release,
// without consulting package entry points or looking up dependencies in the project.
const releases = fs.readFileSync(path.join(__dirname, 'forma-typescript.sha256'), 'utf8').split(/\s+/)

function read(root, built, asked, out) {
    const names = new Map()
    function relative(file) {
        if (!names.has(file)) names.set(file, slash(path.relative(root, file)))
        return names.get(file)
    }
    const inside = file => file !== '..' && !file.startsWith('../') && !path.isAbsolute(file) && !packages(file)
    const files = new Map()
    // In another worktree, dependencies may only be installed where the project was built.
    function installed(file) {
        const name = relative(file)
        return root !== built && packages(name) && !name.startsWith('../') && !fs.existsSync(file)
            ? path.join(built, name) : file
    }
    const loaded = new Map()
    function verified(file, hashes, imports) {
        if (!loaded.has(file)) {
            const bytes = fs.statSync(file, { throwIfNoEntry: false })?.isFile() && fs.readFileSync(file)
            if (bytes && hashes.includes(sum(bytes))) {
                const module = { exports: {} }
                const load = require('node:vm').compileFunction(bytes.toString(),
                    ['module', 'exports', 'require', '__filename', '__dirname'], { filename: file })
                load(module, module.exports, imports, file, path.dirname(file))
                loaded.set(file, module.exports)
            } else loaded.set(file, null)
        }
        return loaded.get(file)
    }
    function lookup(folder, name, hashes, imports, fallback = name) {
        for (let here = folder; inside(relative(here)); here = path.dirname(here)) {
            const file = installed(here + '/node_modules/' + name)
            const found = verified(file, hashes, imports)
            if (found) return found
            if (!relative(here)) break
        }
        return verified(path.join(__dirname, fallback), hashes, imports)
    }
    function find(folder) {
        const ts = lookup(folder, 'typescript/lib/typescript.js', releases, require, 'typescript.js')
        if (ts) return ts
        throw Error('TypeScript compiler missing. Run sh deploy/build.sh or npm install --ignore-scripts --save-dev typescript@6.0.3')
    }
    // A file that is missing today may take the place of another tomorrow.
    function hash(file) {
        if (!files.has(file)) {
            const full = path.join(root, file)
            files.set(file, fs.statSync(full, { throwIfNoEntry: false })?.isFile() ? sum(fs.readFileSync(full)) : '')
        }
        return files.get(file)
    }
    const configs = new Map()
    const all = new Set(asked)
    function project(file) {
        if (configs.has(file) || !inside(relative(file))) return
        const ts = find(path.dirname(file))
        const inputs = new Set([file])
        const host = { ...ts.sys, onUnRecoverableConfigFileDiagnostic() {},
            readFile(name) {
                inputs.add(name)
                if (inside(relative(name))) hash(relative(name))
                return ts.sys.readFile(installed(name))
            },
        }
        const extensions = svelte ? [{ extension: '.svelte', isMixedContent: true, scriptKind: ts.ScriptKind.Deferred }] : undefined
        const config = ts.getParsedCommandLineOfConfigFile(file, {}, host, undefined, undefined, extensions)
        configs.set(file, { ts, config, inputs })
        for (const ref of config?.projectReferences ?? []) project(ts.resolveProjectReferencePath(ref))
    }
    // Configurations may name files outside their own folder. Git also tells us about files added
    // since the last run. A folder listed on its own need not belong to any repository.
    let paths
    try {
        paths = execFileSync('git', ['-C', root, 'ls-files', '-co', '--exclude-standard', '-z'],
            { encoding: 'utf8', windowsHide: true, stdio: ['ignore', 'pipe', 'ignore'], maxBuffer: 64 << 20 }).split('\0')
    } catch {
        paths = find(root).sys.readDirectory(root, undefined, ['**/node_modules', '**/.git']).map(relative)
    }
    const projects = []
    let components = asked.some(file => file.endsWith('.svelte'))
    for (const file of paths.filter(inside)) {
        if (source(file)) all.add(file)
        if (file.endsWith('.svelte')) components = true
        if (/(^|\/)[tj]sconfig\.json$/.test(file)) projects.push(root + '/' + file)
    }
    const svelte = components && require('./forma-typescript.svelte.cjs')(lookup, name => all.has(relative(name)), componentFile)
    projects.forEach(project)
    const owner = new Map()
    for (const [, p] of [...configs].sort(([a], [b]) => a.length - b.length)) {
        for (const name of p.config?.fileNames ?? []) owner.set(relative(name), p)
    }
    const loose = new Map()
    for (const file of all) {
        if (owner.has(file)) continue
        const ts = find(path.dirname(root + '/' + file))
        if (!loose.has(ts)) loose.set(ts, { ts, config: {
            fileNames: [],
            options: { allowJs: true, target: ts.ScriptTarget.ESNext, module: ts.ModuleKind.ESNext,
                moduleResolution: ts.ModuleResolutionKind.Bundler, jsx: ts.JsxEmit.Preserve, noEmit: true },
        } })
        const project = loose.get(ts)
        project.config.fileNames.push(root + '/' + file)
        owner.set(file, project)
    }
    const groups = new Map()
    for (const file of asked) {
        const key = owner.get(file)
        if (!groups.has(key)) groups.set(key, [])
        groups.get(key).push(file)
    }
    const fd = fs.openSync(out + '.part', 'w')
    for (const [{ ts, config }, units] of groups) {
        const host = ts.createCompilerHost(config.options, true)
        // A save during the run must not put yesterday's facts under today's hash.
        host.readFile = name => {
            if (all.has(relative(name))) hash(relative(name))
            return ts.sys.readFile(installed(name))
        }
        host.useSourceOfProjectReferenceRedirect = () => true
        if (root !== built) {
            for (const key of ['fileExists', 'directoryExists']) {
                const original = host[key]
                host[key] = file => original(installed(file))
            }
        }
        const rootNames = svelte ? svelte.prepare(ts, config, host) : config.fileNames
        const program = ts.createProgram({ rootNames, options: config.options,
            projectReferences: config.projectReferences, host })
        const ours = sf => sf && all.has(relative(sf.fileName))
        const tell = facts(ts, program, relative, ours)
        const sources = program.getSourceFiles().filter(ours)
        const globals = sources.filter(sf => !ts.isExternalModule(sf) && !sf.commonJsModuleIndicator || sf.moduleAugmentations?.length)
        const dependencies = new Map()
        function imports(sf) {
            if (dependencies.has(sf)) return dependencies.get(sf)
            const paths = new Set([relative(sf.fileName)])
            const uses = new Set()
            for (const spec of sf.imports ?? []) {
                const found = program.getResolvedModuleFromModuleSpecifier?.(spec, sf)
                    ?? host.resolveModuleNameLiterals?.([spec], sf.fileName, undefined, config.options, sf)[0]
                    ?? ts.resolveModuleName(spec.text, sf.fileName, config.options, host)
                for (const name of [...found.failedLookupLocations ?? [], ...found.affectingLocations ?? []]) {
                    if (inside(relative(name))) paths.add(relative(name))
                    const component = componentFile(name)
                    if (component && inside(relative(component))) paths.add(relative(component))
                }
                const target = found.resolvedModule?.resolvedFileName
                if (target && ours(program.getSourceFile(target))) uses.add(program.getSourceFile(target))
            }
            const result = { paths, uses }
            dependencies.set(sf, result)
            return result
        }
        for (const unit of units) {
            try {
                const sf = program.getSourceFile(root + '/' + unit)
                if (!sf) throw Error('the compiler did not read this file')
                const lines = tell(sf)
                const inputs = new Set()
                const take = name => {
                    const file = relative(name)
                    if (inside(file)) inputs.add(file)
                }
                for (const { inputs: names } of configs.values()) names.forEach(take)
                for (let folder = path.dirname(sf.fileName); inside(relative(folder)); folder = path.dirname(folder)) {
                    for (const name of ['tsconfig.json', 'jsconfig.json', 'package.json']) take(path.join(folder, name))
                    if (!relative(folder)) break
                }
                const seen = new Set([sf, ...globals])
                let errors = config.errors?.length > 0
                for (const file of seen) {
                    if (file.parseDiagnostics.length || file.svelte?.broken) errors = true
                    const { paths, uses } = imports(file)
                    for (const name of paths) inputs.add(name)
                    for (const other of uses) seen.add(other)
                }
                for (const file of inputs) lines.add(['H', file, hash(file)].join('\t'))
                lines.add(['Z', unit, errors ? 'errors' : 'whole'].join('\t'))
                fs.writeFileSync(fd, [...lines].join('\n') + '\n')
            } catch (error) {
                console.error(unit + ': ' + oneLine(error.message))
                process.exitCode = 1
            }
        }
    }
    fs.closeSync(fd)
    fs.renameSync(out + '.part', out)
}


// A symbol belongs to this program. Its id has to be the same in every program that sees it.
function facts(ts, program, relative, ours) {
    const check = program.getTypeChecker()
    const items = new Map()
    const indexed = new Set()
    function line(node) {
        const sf = node.getSourceFile()
        if (sf.svelte) return sf.svelte.line(sf.svelte.position(node))
        return sf.getLineAndCharacterOfPosition(node.getStart()).line + 1
    }
    const unwrap = node => {
        while (ts.isParenthesizedExpression(node) || ts.isNonNullExpression(node) ||
            ts.isAsExpression(node) || ts.isSatisfiesExpression(node)) node = node.expression
        return node
    }
    function index(sf) {
        if (indexed.has(sf)) return
        indexed.add(sf)
        const file = relative(sf.fileName)
        const stem = path.basename(file, path.extname(file))
        const seen = new Set()
        const original = sf.svelte
        if (original?.broken) return
        if (original?.last) {
            // The default export is the component itself. Its declaration in the conversion
            // can be a class, a variable or a function, none of them written in the file.
            const component = { id: 'ts|' + file + '|default', display: stem, node: sf, fn: true }
            items.set(sf, component)
            const exp = sf.statements.find(ts.isExportAssignment)
            const decl = exp && symbol(exp.expression)?.valueDeclaration
            if (decl) items.set(decl, component)
        }
        function visit(node, around) {
            const method = ts.isMethodDeclaration(node) || ts.isMethodSignature(node)
            const fn = method || ts.isFunctionDeclaration(node) || ts.isConstructorDeclaration(node) ||
                ts.isFunctionExpression(node) || ts.isArrowFunction(node) || ts.isAccessor(node)
            const type = ts.isClassLike(node) || ts.isInterfaceDeclaration(node)
            const field = ts.isPropertySignature(node) || ts.isPropertyDeclaration(node) &&
                !(node.initializer && ts.isFunctionLike(node.initializer))
            const object = ts.isObjectLiteralExpression(node)
            if (fn || type || field || object) {
                let at = node
                if (object || ts.isFunctionExpression(node) || ts.isArrowFunction(node) || ts.isClassExpression(node)) {
                    const parent = node.parent
                    if (ts.isVariableDeclaration(parent) || ts.isPropertyAssignment(parent) ||
                        ts.isPropertyDeclaration(parent) || ts.isExportAssignment(parent) ||
                        ts.isBinaryExpression(parent) && parent.right === node) at = parent
                }
                let name = at.name?.text
                if (ts.isConstructorDeclaration(node)) name = 'constructor'
                if (ts.isExportAssignment(at) || !name && ts.getCombinedModifierFlags(node) & ts.ModifierFlags.Default) name = 'default'
                if (ts.isBinaryExpression(at)) name = at.left.getText()
                if (ts.isAccessor(node)) name += ts.isGetAccessorDeclaration(node) ? '.get' : '.set'
                const extent = name && original?.extent(at, node)
                if (name && (!original || extent)) {
                    around = around ? around + '.' + name : name
                    if (!object) {
                        let id = 'ts|' + file + '|' + around
                        if (seen.has(id)) id += '@@' + file + ':' + (original ? original.position(at) : node.getStart())
                        seen.add(id)
                        const display = type || around.includes('.') ? around : stem + '.' + name
                        const virtual = method && !ts.isObjectLiteralExpression(node.parent) && !ts.isPrivateIdentifier(node.name) &&
                            !(ts.getCombinedModifierFlags(node) & (ts.ModifierFlags.Static | ts.ModifierFlags.Private))
                        const flags = (node.body ? 'd' : '') + (virtual ? 'v' : '') + (node.typeParameters ? 't' : '')
                        const item = { id, display, node, at, fn, type, flags: flags || '-', virtual, extent }
                        items.set(node, item)
                        items.set(at, item)
                    }
                }
            }
            node.forEachChild(child => visit(child, around))
        }
        visit(sf, '')
    }
    function item(node) {
        if (!node || !ours(node.getSourceFile())) return
        index(node.getSourceFile())
        return items.get(node)
    }
    function symbol(node) {
        const s = check.getSymbolAtLocation(node)
        return s?.flags & ts.SymbolFlags.Alias ? check.getAliasedSymbol(s) : s
    }
    function declared(s) {
        const declarations = s?.declarations ?? []
        const node = declarations.find(d => ts.isFunctionLike(d) && d.body) ?? s?.valueDeclaration ?? declarations[0]
        return item(node)
    }
    return sf => {
        index(sf)
        const file = relative(sf.fileName)
        const lines = new Set()
        const say = (...words) => lines.add(words.map(word => oneLine(String(word))).join('\t'))
        const original = sf.svelte
        if (original?.broken) return lines
        const component = items.get(sf)
        const called = new Set()
        function call(node, expr, from) {
            const value = unwrap(expr)
            const word = ts.isPropertyAccessExpression(value) ? value.name :
                ts.isElementAccessExpression(value) ? value.argumentExpression : value
            if (original && (!original.calls.has(original.position(node)) || original.position(word) < 0)) return
            called.add(word)
            const at = line(word)
            const name = word.text ?? 'a value'
            const signature = check.getResolvedSignature(node)?.declaration
            const s = symbol(value)
            const target = declared(s)
            const built = ts.isNewExpression(node) || value.kind === ts.SyntaxKind.SuperKeyword
            if (built && target?.type) say('R', from, target.id, 'builds', file, at)
            // A union of different methods can have one common signature. It has no single target.
            const type = check.getNonNullableType(check.getTypeAtLocation(value))
            let to = target?.fn && (target.node.body || ts.isSourceFile(target.node)) ? target : item(signature) ?? target
            // A parameter of type 'typeof price' need not be price. In a component even
            // two different branches of an expression can share one signature.
            const variable = s?.valueDeclaration
            if (original && !s || type.isUnion() || type.flags & ts.TypeFlags.Any ||
                variable && (ts.isParameter(variable) || ts.isVariableDeclaration(variable) && variable.type)) to = undefined
            if (to?.fn) {
                const open = to.virtual && value.expression?.kind !== ts.SyntaxKind.SuperKeyword
                say('E', from, to.id, built ? 'builds' : open ? 'virtual' : 'call', file, at, '-')
                if (ts.isMethodSignature(to.node)) say('U', from, file, at, name)
            } else if (!built || !target?.type) {
                const outside = signature && !ours(signature.getSourceFile())
                say(outside ? 'X' : 'U', from, file, at, name)
            }
        }
        function use(node, from) {
            const parent = node.parent
            if (called.has(node) || ts.isJsxClosingElement(parent)) return
            if (original && original.position(node) < 0) return
            let s
            if (ts.isShorthandPropertyAssignment(parent)) s = check.getShorthandAssignmentValueSymbol(parent)
            else if (ts.isExportSpecifier(parent)) s = check.getExportSpecifierLocalTargetSymbol(parent)
            else if (!ts.isDeclarationName(node)) s = symbol(node)
            // The converter binds $store to a read of the store. Ask the checker about that
            // argument, so an import alias or a local binding leads to the right declaration.
            let to = declared(s)
            const store = original?.store(node, s?.valueDeclaration)
            const decl = store && symbol(store)?.valueDeclaration
            if (decl && ts.isVariableDeclaration(decl) && ours(decl.getSourceFile())) {
                const source = decl.getSourceFile()
                const unit = relative(source.fileName)
                const start = source.svelte ? source.svelte.position(decl) : decl.getStart()
                if (start < 0) return
                const name = decl.name.getText()
                to = { id: 'ts|' + unit + '|store|' + name + '@@' + unit + ':' + start }
                say('N', to.id, unit, line(decl), 'global', path.parse(unit).name + '.' + name, '-')
            }
            if (!to) return
            if (to.fn && !ts.isAccessor(to.node)) {
                say('E', from, to.id, 'names', file, line(node), '-')
            } else if (to.type) {
                say('R', from, to.id, 'type', file, line(node))
            } else {
                const access = ts.isPropertyAccessExpression(parent) ? parent : node
                const up = access.parent
                const op = ts.isBinaryExpression(up) && up.left === access && up.operatorToken.kind
                const written = op >= ts.SyntaxKind.FirstAssignment && op <= ts.SyntaxKind.LastAssignment ||
                    ts.isPostfixUnaryExpression(up) || ts.isPrefixUnaryExpression(up) &&
                    [ts.SyntaxKind.PlusPlusToken, ts.SyntaxKind.MinusMinusToken].includes(up.operator)
                if (to.fn) {
                    for (const decl of s.declarations) {
                        if (ts.isGetAccessorDeclaration(decl) && op !== ts.SyntaxKind.EqualsToken ||
                            ts.isSetAccessorDeclaration(decl) && written) say('E', from, item(decl).id, 'call', file, line(node), '-')
                    }
                } else {
                    if (written) say('R', from, to.id, 'writes', file, line(node))
                    if (op !== ts.SyntaxKind.EqualsToken) say('R', from, to.id, 'reads', file, line(node))
                }
            }
        }
        function visit(node, from) {
            if (component && node.parent === sf && original.inModule(node)) from = 'outside:' + file
            const own = items.get(node)
            if (own && own.node === node && node !== sf) {
                const first = own.extent?.first ?? line(own.at)
                if (own.fn) {
                    const last = own.extent?.last ?? sf.getLineAndCharacterOfPosition(node.end - 1).line + 1
                    const head = own.extent?.head ?? sf.text.slice(own.at.getStart(), node.body?.getStart() ?? node.end)
                    say('F', own.id, file, first, last, own.flags, own.display, head.replace(/\s+/g, ' ').trim())
                    from = own.id
                    if (own.virtual) {
                        for (const clause of node.parent.heritageClauses ?? []) {
                            for (const base of clause.types) {
                                const other = declared(check.getTypeAtLocation(base).getProperty(node.name.text))
                                if (other?.fn) say('O', own.id, other.id)
                            }
                        }
                    }
                } else {
                    say('N', own.id, file, first, own.type ? 'type' : 'field', own.display, '-')
                }
            }
            if (ts.isImportDeclaration(node) || ts.isImportEqualsDeclaration(node)) return
            if (ts.isCallExpression(node) || ts.isNewExpression(node)) call(node, node.expression, from)
            if (ts.isTaggedTemplateExpression(node)) call(node, node.tag, from)
            if (ts.isIdentifier(node) || ts.isPrivateIdentifier(node)) use(node, from)
            node.forEachChild(child => visit(child, from))
        }
        visit(sf, component?.id ?? 'outside:' + file)
        if (component) say('F', component.id, file, 1, original.last, 'd', component.display, component.display)
        return lines
    }
}

try {
    read(argument('root'), argument('built'), fs.readFileSync(argument('units'), 'utf8').split(/\r?\n/).filter(Boolean),
        argument('out'))
} catch (error) {
    console.error(oneLine(error.message))
    process.exitCode = 1
}
