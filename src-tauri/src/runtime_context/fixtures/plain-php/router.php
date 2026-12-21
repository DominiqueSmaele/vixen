<?php

// A plain PHP site for the reporter's tests: files are sent as they are, anything else is a
// page that trips a warning and answers 404.

$path = parse_url($_SERVER['REQUEST_URI'], PHP_URL_PATH);
if ($path !== '/' && is_file(__DIR__ . $path)) {
    return false;
}
$order = [];
echo 'order ' . @$order['missing'] . "\n";
echo 'total ' . $order['total'] . "\n";
http_response_code(404);
echo "no such page\n";
