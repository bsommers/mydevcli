export async function findUser(db: Db, id: string) {
  return db.query("SELECT * FROM users WHERE id = '" + id + "'");
}
