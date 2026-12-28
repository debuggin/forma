// What the compiler should know of the made-up projects, including the calls that remain open.
const assert = require('node:assert/strict')
const fs = require('node:fs')
const path = require('node:path')
const { spawnSync } = require('node:child_process')

const folder = fs.mkdtempSync(path.join(require('node:os').tmpdir(), 'forma TS '))
const root = path.join(folder, 'café')
const list = path.join(folder, 'units')
const out = path.join(folder, 'told')
const units = ['lib/fare.ts', 'lib/index.ts', 'app/buy.tsx', 'js/stock.cjs', 'js/use.js', 'js/link.jsx',
    'other.mts', 'extra.mjs', 'left.cts']

function read(asked) {
    fs.writeFileSync(list, asked.join('\n'))
    const run = spawnSync(process.execPath, [path.join(__dirname, 'forma-typescript.cjs'),
        '--root', root, '--built', root, '--units', list, '--out', out], { encoding: 'utf8' })
    assert.equal(run.status, 0, run.stderr)
    return fs.readFileSync(out, 'utf8').trimEnd().split('\n').map(line => line.split('\t'))
}

try {
    const copy = path.join(folder, 'cases')
    fs.cpSync(path.join(__dirname, 'cases'), copy, { recursive: true })
    fs.renameSync(copy, root)
    const modules = path.join(root, 'node_modules')
    fs.mkdirSync(modules)
    fs.symlinkSync(path.resolve(process.argv[2]), path.join(modules, 'typescript'), 'junction')
    fs.writeFileSync(path.join(modules, 'other.js'), 'throw Error("must not run"); exports.sale = () => 1')
    const told = read(units)
    const of = kind => told.filter(line => line[0] === kind)
    const has = (...words) => told.some(line => words.every((word, i) => word === '*' || word === line[i]))
    assert.deepEqual(of('Z').map(line => line[1]).sort(), [...units].sort())
    assert.deepEqual(of('Z').filter(line => line[2] !== 'whole'), [])
    assert(!told.some(line => line.join(' ').includes('node_modules')))
    const names = new Map([...of('F'), ...of('N')].map(line => [line[1], line[6 - Number(line[0] === 'N')]]))
    for (const [, from, to] of [...of('E'), ...of('R'), ...of('O')]) {
        assert(names.has(to), to)
        assert(names.has(from) || from.startsWith('outside:'), from)
    }
    const edges = of('E').filter(line => line[3] !== 'names').map(([, from, to, how]) =>
        [names.get(from), how, names.get(to)].join(' '))
    assert.deepEqual(edges.sort(), [
        'fare.sale call fare.price', 'till.price call fare.price', 'buy.buy call till.price',
        'buy.buy call fare.sale', 'buy.buy virtual Ticket.pay', 'buy.keep call buy.later',
        'buy.run call buy.buy', 'use.total call stock.price', 'use.unknown call use.total',
        'extra.offer call other.free', 'left.reduced call left.reduce',
        'Return.raise call Return.total.get', 'Return.raise call Return.total.set',
    ].sort())
    const id = name => [...names].find(([, value]) => value === name)?.[0]
    assert(has('O', id('Return.pay'), id('Ticket.pay')))
    assert(has('R', id('buy.run'), id('Return'), 'builds'))
    assert(has('R', id('Return.pay'), id('Return.cost'), 'reads'))
    assert(has('E', id('buy.keep'), id('fare.sale'), 'names'))
    assert(has('E', id('buy.show'), id('buy.Button'), 'names'))
    assert(has('E', id('link.show'), id('link.Link'), 'names'))
    assert(has('U', id('use.unknown'), 'js/use.js', '3', 'price'))
    assert(has('U', id('buy.later'), 'app/buy.tsx', '9', 'f'))
    assert(has('U', id('fare.pass'), 'lib/fare.ts', '*', 'f'))
    assert(has('X', id('use.bookstore'), 'js/use.js', '*', 'sale'))
    const inputs = read(['app/buy.tsx']).filter(line => line[0] === 'H').map(line => line[1])
    for (const input of ['tsconfig.json', 'lib/tsconfig.json', 'lib/index.ts', 'lib/fare.ts']) {
        assert(inputs.includes(input), input)
    }
    fs.appendFileSync(path.join(root, 'lib/fare.ts'), 'function broken( {')
    const again = read(['app/buy.tsx', 'lib/fare.ts', 'js/use.js'])
    assert.deepEqual(again.filter(line => line[0] === 'Z' && line[2] === 'errors').map(line => line[1]).sort(),
        ['app/buy.tsx', 'lib/fare.ts'])
} finally {
    fs.rmSync(folder, { recursive: true, force: true })
}
