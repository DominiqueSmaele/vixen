// A Node app for the reporter's tests: a stylesheet, and an orders page that queries,
// logs, calls another server with fetch and with http, and answers 201.
const http = require('http');
const { Client } = require('./pg.cjs');

const external = process.env.EXTERNAL_URL;
http.createServer(async (request, response) => {
    if (request.url === '/app.css') {
        response.writeHead(200, { 'content-type': 'text/css' });
        response.end('body {}');
        return;
    }
    await new Client().query('select * from orders where id = 7');
    console.log('looking up order', 7);
    console.error('payment failed');
    console.dir({ total: 1999 });
    const fetched = await fetch(`${external}/charges`, { method: 'POST' });
    await new Promise((resolve) => http.get(`${external}/rates`, (answer) => answer.resume().on('end', resolve)));
    response.writeHead(201, { 'content-type': 'text/plain' });
    response.end(`checked ${fetched.status}\n`);
}).listen(Number(process.env.PORT), '127.0.0.1');
