CREATE TABLE orders (
    id   BIGINT PRIMARY KEY,
    note TEXT,
    paid BOOLEAN NOT NULL DEFAULT false
);

CREATE VIEW open_orders AS SELECT id, note FROM orders WHERE NOT paid;

CREATE FUNCTION close_order(which BIGINT) RETURNS void LANGUAGE plpgsql AS $$
BEGIN
    UPDATE orders SET paid = true WHERE id = which;
    EXECUTE format('DELETE FROM %I WHERE id = $1', 'parked') USING which;
END;
$$;
