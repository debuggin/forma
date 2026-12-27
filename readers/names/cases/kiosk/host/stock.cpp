int exec(void* db, const char* sql);

void make(void* db) {
    exec(db, "CREATE TABLE stock (article INTEGER PRIMARY KEY, name TEXT, amount INTEGER)");
    exec(db, "CREATE VIEW scarce AS SELECT article, name FROM stock WHERE amount < 3");
}

void use(void* db, const char* more) {
    exec(db, "INSERT INTO stock VALUES (1, 'bread', 4)");
    exec(db, "SELECT COALESCE(name, '') FROM scarce");
    exec(db, "SELECT price FROM stock");
    exec(db, "SELECT weight FROM delivery");
    exec(db, "not a statement FROM stock");
}
