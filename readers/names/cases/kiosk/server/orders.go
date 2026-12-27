package server

import "context"

type pool interface {
	Exec(ctx context.Context, sql string, args ...any) error
}

const listOrders = `SELECT id, COALESCE(note, '') FROM orders WHERE paid`

func save(ctx context.Context, db pool, table string) {
	db.Exec(ctx, "INSERT INTO orders (id, note) VALUES ($1, $2)", 1, "")
	db.Exec(ctx, "UPDATE orders SET paid = true, "+
		"note = NULL WHERE id = $1", 1)
	db.Exec(ctx, listOrders)
	db.Exec(ctx, "DELETE FROM "+table+" WHERE id = $1", 1)
	db.Exec(ctx, "SELECT colour FROM orders")
	db.Exec(ctx, "SELECT o::text FROM orders o")
}
