<?php

// A pretend Laravel app for the reporter's tests: just enough of Laravel's container, events
// and Symfony's dumper for the reporter to hook into, then one request's worth of events.

namespace Illuminate\Container {
    class Container
    {
        protected static $instance;

        public static function setInstance($container)
        {
            static::$instance = $container;
        }
    }
}

namespace Illuminate\Foundation {
    class Application extends \Illuminate\Container\Container
    {
        private $bootedCallbacks = [];
        public $events;

        public function __construct()
        {
            $this->events = new \Illuminate\Events\Dispatcher();
            static::setInstance($this);
        }

        public function booted($callback)
        {
            $this->bootedCallbacks[] = $callback;
        }

        public function make($name)
        {
            return $this->events;
        }

        public function boot()
        {
            foreach ($this->bootedCallbacks as $callback) {
                $callback($this);
            }
        }
    }
}

namespace Illuminate\Events {
    class Dispatcher
    {
        private $listeners = [];

        public function listen($event, $listener)
        {
            $this->listeners[$event][] = $listener;
        }

        public function dispatch($event)
        {
            foreach ($this->listeners[get_class($event)] ?? [] as $listener) {
                $listener($event);
            }
        }
    }
}

namespace Illuminate\Database\Events {
    class QueryExecuted
    {
        public $sql = 'select * from users where id = ?';
        public $bindings = [7];
        public $time = 1.25;
        public $connectionName = 'mysql';

        public function toRawSql()
        {
            return 'select * from users where id = 7';
        }
    }
}

namespace Illuminate\Log\Events {
    class MessageLogged
    {
        public $level = 'error';
        public $message = 'Payment failed';
        public $context;

        public function __construct()
        {
            $this->context = ['order' => 42, 'exception' => new \RuntimeException('card declined')];
        }
    }
}

namespace Illuminate\Queue\Events {
    class JobQueued
    {
        public $connectionName = 'redis';
        public $queue = 'mails';
        public $job;

        public function __construct()
        {
            $this->job = new \App\Jobs\SendReceipt();
        }
    }
}

namespace Illuminate\Http\Client {
    class Request
    {
        public function method()
        {
            return 'POST';
        }

        public function url()
        {
            return 'https://api.example.com/charges';
        }
    }

    class Response
    {
        public function status()
        {
            return 402;
        }
    }
}

namespace Illuminate\Http\Client\Events {
    class RequestSending
    {
        public $request;

        public function __construct($request)
        {
            $this->request = $request;
        }
    }

    class ResponseReceived
    {
        public $request;
        public $response;

        public function __construct($request, $response)
        {
            $this->request = $request;
            $this->response = $response;
        }
    }
}

namespace Illuminate\Foundation\Http\Events {
    class RequestHandled
    {
        public $request;
        public $response;

        public function __construct()
        {
            $this->request = new class {
                public function getMethod()
                {
                    return 'POST';
                }

                public function getRequestUri()
                {
                    return '/checkout?step=pay';
                }

                public function route()
                {
                    return new class {
                        public function uri()
                        {
                            return 'checkout';
                        }

                        public function getName()
                        {
                            return 'checkout.pay';
                        }
                    };
                }
            };
            $this->response = new class {
                public function getStatusCode()
                {
                    return 422;
                }
            };
        }
    }
}

namespace Symfony\Component\VarDumper {
    class VarDumper
    {
        private static $handler;

        public static function setHandler($handler = null)
        {
            $previous = self::$handler;
            self::$handler = $handler;
            return $previous;
        }

        public static function dump($value, $label = null)
        {
            return (self::$handler)($value, $label);
        }
    }
}

namespace Symfony\Component\VarDumper\Cloner {
    class VarCloner
    {
        public function cloneVar($value)
        {
            return $value;
        }
    }
}

namespace Symfony\Component\VarDumper\Dumper {
    class CliDumper
    {
        public function setColors($colors)
        {
        }

        public function dump($data, $output)
        {
            return var_export($data, true);
        }
    }
}

namespace App\Jobs {
    class SendReceipt
    {
    }
}

namespace {
    // The app's own dumper, which keeps showing dumps on the page.
    \Symfony\Component\VarDumper\VarDumper::setHandler(function ($value) {
        echo 'app dumped ' . json_encode($value) . "\n";
    });
    $app = new \Illuminate\Foundation\Application();
    // Laravel loads classes as it goes; the reporter notices the application on the next one.
    class_exists('App\Providers\NotThere');
    $app->boot();
    $events = $app->events;
    $events->dispatch(new \Illuminate\Database\Events\QueryExecuted());
    $events->dispatch(new \Illuminate\Log\Events\MessageLogged());
    $events->dispatch(new \Illuminate\Queue\Events\JobQueued());
    $outgoing = new \Illuminate\Http\Client\Request();
    $events->dispatch(new \Illuminate\Http\Client\Events\RequestSending($outgoing));
    $events->dispatch(new \Illuminate\Http\Client\Events\ResponseReceived($outgoing, new \Illuminate\Http\Client\Response()));
    \Symfony\Component\VarDumper\VarDumper::dump(['total' => 1999]);
    $events->dispatch(new \Illuminate\Foundation\Http\Events\RequestHandled());
    http_response_code(422);
    echo "the page answered\n";
}
