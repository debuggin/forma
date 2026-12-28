import sell, { fare as get, Ticket, Return } from 'shop'

const till = {
    price: () => get(),
}

function buy(t: Ticket) { return t.pay() + till.price() + sell() }
function Button() { return <button /> }
function later(f: () => number) { return f() }
function keep() { return later(sell) }
function show() { return <Button /> }
function run() { return buy(new Return()) }
