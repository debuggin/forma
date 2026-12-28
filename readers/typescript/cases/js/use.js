const { price: cost } = require('./stock.cjs')
function total() { return cost() }
function unknown(x) { return x.price() + total() }
module.exports = { total }
function bookstore() { return require('other').sale() }
