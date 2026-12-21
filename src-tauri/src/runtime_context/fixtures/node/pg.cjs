// Shaped like the pg driver, as far as the reporter looks: a Client whose query answers
// with a promise, and a Pool.
class Client {
    query(text) {
        return new Promise((resolve) => setTimeout(() => resolve({ rows: [{ id: 7 }], text }), 2));
    }
}
class Pool {}
module.exports = { Client, Pool };
