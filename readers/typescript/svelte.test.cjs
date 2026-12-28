// Exercise the staged reader, including its fallback when the project provides no usable packages.
const assert = require('node:assert/strict')
const fs = require('node:fs')
const path = require('node:path')
const { spawnSync } = require('node:child_process')

const folder = fs.mkdtempSync(path.join(require('node:os').tmpdir(), 'forma Svelte '))
const root = path.join(folder, 'café')
const list = path.join(folder, 'units')
const out = path.join(folder, 'told')
function put(file, text) {
    const target = path.join(root, file)
    fs.mkdirSync(path.dirname(target), { recursive: true })
    fs.writeFileSync(target, text.replaceAll('\n', '\r\n'))
}

function read(...units) {
    fs.writeFileSync(list, units.join('\n'))
    const run = spawnSync(process.execPath, [path.join(process.argv[2], 'forma-typescript.cjs'),
        '--root', root, '--built', root, '--units', list, '--out', out], { encoding: 'utf8' })
    assert.equal(run.status, 0, run.stderr)
    return fs.readFileSync(out, 'utf8').trimEnd().split('\n').map(line => line.split('\t'))
}

try {
    put('tsconfig.json', '{"compilerOptions":{"moduleResolution":"bundler","module":"ESNext","paths":{"ui/*":["./src/*"]}},"include":["src"]}')
    put('svelte.config.js', 'throw Error("must not run")')
    put('node_modules/svelte2tsx/dist/common.js', 'throw Error("must not run")')
    put('node_modules/svelte/compiler/index.js', 'throw Error("must not run")')
    if (process.argv[3]) fs.symlinkSync(path.resolve(process.argv[3]), path.join(root, 'node_modules/typescript'), 'junction')
    put('src/math.ts', `export function price(n: number) { return n }
export const count = { subscribe() {} }
export function focus() {}`)
    put('src/index.ts', `export { subtotal } from 'ui/Shop.svelte'`)
    put('src/main.ts', `import { subtotal } from './index'
export function bill() { return subtotal() }`)
    put('Empty.svelte', '')
    const before = read('src/main.ts', 'Empty.svelte')
    assert(!before.some(row => row[0] === 'F' && row[2] === 'Empty.svelte'))
    assert(before.some(row => row[0] === 'H' && row[1] === 'src/Shop.svelte' && !row[2]))
    put('src/Card.svelte', `<script>export let value</script>
<b>{value}</b>`)
    put('src/Shop.svelte', `<script module lang="ts">
    import { price } from './math'
    export function subtotal() { return price(1) }
</script>
<script lang="ts">
    import Card from './Card.svelte'
    import { count as stock, focus } from './math'
    const buy = () => {
        $stock = subtotal()
    }
    function run(x: any) { x.price(); return Math.round(price(3)) }
</script>
{#snippet row(i: number)}
    <Card value={price(i)} />
    <button onclick={buy} use:focus>🙂 {price($stock)}</button>
{/snippet}
<button onclick={() => buy()}>shop</button>
{@render row(1)}
<!-- price() -->
<style>button { color: red }</style>`)
    put('Legacy.svelte', `<script context="module">export function cost() { return 1 } cost()</script>
<script>function pay() { return cost() }
function choose(ok) { return (ok ? cost : pay)() }</script>
<button on:click={pay}>{cost()}</button>`)
    const files = ['src/main.ts', 'src/index.ts', 'src/math.ts', 'src/Shop.svelte', 'src/Card.svelte', 'Legacy.svelte']
    const facts = read(...files)
    const of = kind => facts.filter(row => row[0] === kind)
    const names = new Map([...of('F'), ...of('N')].map(row => [row[1], row[row[0] === 'F' ? 6 : 5]]))
    const has = (...words) => facts.some(row => words.every((word, i) => word === '*' || word === row[i]))
    assert.deepEqual(of('Z').filter(row => row[2] !== 'whole'), [])
    assert.deepEqual(of('Z').map(row => row[1]).sort(), files.sort())
    const edges = of('E').map(([, from, to, how, file, line]) => {
        assert(names.has(to), to)
        return [file, line, names.get(from) ?? from, how, names.get(to)].join(' ')
    })
    assert.deepEqual(edges.sort(), [
        'src/main.ts 2 main.bill call Shop.subtotal',
        'src/index.ts 1 outside:src/index.ts names Shop.subtotal',
        'src/Shop.svelte 3 Shop.subtotal call math.price',
        'src/Shop.svelte 9 Shop.buy call Shop.subtotal',
        'src/Shop.svelte 11 Shop.run call math.price',
        'src/Shop.svelte 14 Shop.row names Card',
        'src/Shop.svelte 14 Shop.row call math.price',
        'src/Shop.svelte 15 Shop.row names Shop.buy',
        'src/Shop.svelte 15 Shop.row names math.focus',
        'src/Shop.svelte 15 Shop.row call math.price',
        'src/Shop.svelte 17 Shop call Shop.buy',
        'src/Shop.svelte 18 Shop call Shop.row',
        'Legacy.svelte 1 outside:Legacy.svelte call Legacy.cost',
        'Legacy.svelte 2 Legacy.pay call Legacy.cost',
        'Legacy.svelte 3 Legacy.choose names Legacy.cost',
        'Legacy.svelte 3 Legacy.choose names Legacy.pay',
        'Legacy.svelte 4 Legacy names Legacy.pay',
        'Legacy.svelte 4 Legacy call Legacy.cost',
    ].sort())
    assert.deepEqual(of('U'), [
        ['U', 'ts|src/Shop.svelte|run', 'src/Shop.svelte', '11', 'price'],
        ['U', 'ts|Legacy.svelte|choose', 'Legacy.svelte', '3', 'a value'],
    ])
    assert.deepEqual(of('X'), [['X', 'ts|src/Shop.svelte|run', 'src/Shop.svelte', '11', 'round']])
    assert(has('F', '*', 'src/Shop.svelte', '13', '16', 'd', 'Shop.row'))
    assert(has('F', '*', 'src/Shop.svelte', '8', '10', 'd', 'Shop.buy'))
    assert(!facts.some(row => row.join(' ').includes('__sveltets') || row.join(' ').includes('$$render')))
    const stores = of('R').filter(row => names.get(row[2]) === 'math.count')
    assert.deepEqual(stores.map(row => [row[3], row[5]]).sort(), [['reads', '15'], ['writes', '9']])
    const inputs = read('src/main.ts').filter(row => row[0] === 'H').map(row => row[1])
    for (const file of files.filter(file => file !== 'Legacy.svelte')) assert(inputs.includes(file), file)
    put('src/Shop.svelte', '<script>function broken( {</script>')
    const again = read('src/main.ts', 'src/Shop.svelte', 'Legacy.svelte')
    assert.deepEqual(again.filter(row => row[0] === 'Z' && row[2] === 'errors').map(row => row[1]).sort(),
        ['src/Shop.svelte', 'src/main.ts'])
} finally {
    fs.rmSync(folder, { recursive: true, force: true })
}
