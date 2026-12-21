# Vixen's runtime reporter for Ruby apps. Vixen's dev server loads it into every Ruby process
# of a task's app (through RUBYLIB and RUBYOPT), while "Runtime context" is on in Vixen's
# settings. In a Rails app it listens to Rails' own notifications: for each request a
# controller answers it gathers the queries, log lines, Active Job jobs, p/pp output and
# outgoing Net::HTTP calls, and once the request ends sends them to Vixen. A worker reports
# each job it performs the same way.
#
# It never changes what the app does: everything it does is wrapped so that a failure here,
# or Vixen not answering, leaves the request as it was. It sends at most once per request, to
# 127.0.0.1, and gives up after a second. It loads no gems, so the app's Gemfile decides every
# version.

module VixenRuntime
  # At most this many entries of each kind per request; the rest are only counted.
  MAX_ITEMS = 200
  # Longer text is cut to this many characters.
  MAX_TEXT = 4000
  # How long sending to Vixen may take, in seconds.
  SEND_TIMEOUT = 1.0
  KEY = :vixen_runtime_report

  class << self
    attr_reader :address, :token

    def start
      @address = ENV['VIXEN_RUNTIME_URL']
      @token = ENV['VIXEN_RUNTIME_TOKEN']
      return false if @address.nil? || @token.nil? || @started

      match = %r{\Ahttp://([^/:]+):(\d+)(/.*)?\z}.match(@address)
      return false unless match

      @host = match[1]
      @port = match[2].to_i
      @path = match[3] || '/'
      @started = true
    end

    def quietly
      yield
    rescue Exception # rubocop:disable Lint/RescueException
      nil
    end

    def text(value)
      string = value.is_a?(String) ? value : value.to_s
      string = string.dup.force_encoding(Encoding::UTF_8).scrub('?')
      string.length > MAX_TEXT ? "#{string[0, MAX_TEXT]}…" : string
    end

    def now
      Process.clock_gettime(Process::CLOCK_MONOTONIC)
    end

    def elapsed(started)
      ((now - started) * 1000).round(2)
    end

    def current
      Thread.current[KEY]
    end

    def begin_report(method, url)
      Thread.current[KEY] = {
        'kind' => 'request', 'method' => method.to_s, 'url' => text(url), 'route' => '', 'status' => nil,
        'queries' => [], 'logs' => [], 'jobs' => [], 'dumps' => [], 'http' => [], 'left_out' => 0, 'started' => now
      }
    end

    def add(kind, entry, report = current)
      return if report.nil?

      if report[kind].length >= MAX_ITEMS
        report['left_out'] += 1
      else
        report[kind] << entry
      end
    end

    def finish_report(fields)
      report = current
      Thread.current[KEY] = nil
      return if report.nil?

      started = report.delete('started')
      report.merge!(fields)
      report['duration_ms'] ||= elapsed(started)
      send_report(report)
    end

    # ---- Sending, without the json gem ----------------------------------------------

    def json(value)
      case value
      when Hash then "{#{value.map { |key, item| "#{json(key.to_s)}:#{json(item)}" }.join(',')}}"
      when Array then "[#{value.map { |item| json(item) }.join(',')}]"
      when String then quote(value)
      when Integer then value.to_s
      when Float then value.finite? ? value.to_s : 'null'
      when true then 'true'
      when false then 'false'
      when nil then 'null'
      else quote(value.to_s)
      end
    end

    def quote(string)
      escaped = string.dup.force_encoding(Encoding::UTF_8).scrub('?').gsub(/["\\\u0000-\u001f]/) do |char|
        case char
        when '"' then '\\"'
        when '\\' then '\\\\'
        when "\n" then '\\n'
        when "\r" then '\\r'
        when "\t" then '\\t'
        else format('\\u%04x', char.ord)
        end
      end
      "\"#{escaped}\""
    end

    def send_report(report)
      quietly do
        require 'socket'
        body = json(report)
        head = "POST #{@path} HTTP/1.1\r\nHost: #{@host}:#{@port}\r\nAuthorization: Bearer #{@token}\r\n" \
               "Content-Type: application/json\r\nContent-Length: #{body.bytesize}\r\nConnection: close\r\n\r\n"
        socket = Socket.tcp(@host, @port, connect_timeout: SEND_TIMEOUT)
        begin
          socket.write(head + body)
          # Wait for Vixen's answer, so it has the whole report before the socket closes.
          socket.readpartial(64) if IO.select([socket], nil, nil, SEND_TIMEOUT)
        ensure
          socket.close
        end
      end
    end

    # ---- Rails' notifications, once they exist --------------------------------------

    def watch
      quietly { watch_notifications } unless @notifications
      quietly { watch_net_http } unless @net_http
      quietly { watch_logger } unless @logger
    end

    def watch_notifications
      return unless defined?(::ActiveSupport::Notifications) && ::ActiveSupport::Notifications.respond_to?(:subscribe)

      @notifications = true
      notifications = ::ActiveSupport::Notifications
      notifications.subscribe('start_processing.action_controller') do |*args|
        quietly do
          payload = args.last
          begin_report(payload[:method], payload[:path]) if current.nil?
        end
      end
      notifications.subscribe('process_action.action_controller') do |*args|
        quietly do
          started, finished, payload = args[1], args[2], args.last
          if (error = payload[:exception_object] || payload[:exception])
            name, message = error.is_a?(Array) ? error : [error.class.name, error.message]
            add('logs', { 'level' => 'error', 'message' => text("#{message} (#{name})"), 'context' => '' })
          end
          status = payload[:status] || (error ? 500 : nil)
          duration = started.is_a?(Numeric) || started.is_a?(Time) ? ((finished - started) * 1000).round(2) : nil
          finish_report('status' => status, 'route' => text("#{payload[:controller]}##{payload[:action]}"), 'duration_ms' => duration)
        end
      end
      notifications.subscribe('sql.active_record') do |*args|
        quietly do
          started, finished, payload = args[1], args[2], args.last
          next if current.nil? || %w[SCHEMA TRANSACTION].include?(payload[:name].to_s)

          values = payload[:type_casted_binds]
          values = values.call if values.respond_to?(:call)
          sql = values.nil? || values.empty? ? payload[:sql] : "#{payload[:sql]}  -- #{values.inspect}"
          add('queries', { 'sql' => text(sql), 'duration_ms' => ((finished - started) * 1000).round(2), 'connection' => text(payload[:connection]&.adapter_name || '') })
        end
      end
      %w[enqueue.active_job enqueue_at.active_job].each do |event|
        notifications.subscribe(event) do |*args|
          quietly do
            job = args.last[:job]
            add('jobs', { 'name' => text(job.class.name), 'queue' => text(job.queue_name), 'connection' => text((job.class.queue_adapter_name rescue '')), 'status' => 'queued', 'error' => '' })
          end
        end
      end
      notifications.subscribe('perform.active_job') do |*args|
        quietly do
          payload = args.last
          job = payload[:job]
          error = payload[:exception_object]
          entry = { 'name' => text(job.class.name), 'queue' => text(job.queue_name), 'connection' => '', 'status' => error ? 'failed' : 'ran', 'error' => error ? text("#{error.class}: #{error.message}") : '' }
          if current
            add('jobs', entry)
          else
            # A worker: each job is its own report.
            begin_report('JOB', job.class.name)
            add('jobs', entry)
            finish_report('kind' => 'job', 'status' => error ? 500 : 200)
          end
        end
      end
    end

    def watch_net_http
      return unless defined?(::Net::HTTP)

      @net_http = true
      ::Net::HTTP.prepend(Module.new do
        def request(request, body = nil, &block)
          report = VixenRuntime.current
          return super if report.nil?

          call = VixenRuntime.quietly do
            scheme = use_ssl? ? 'https' : 'http'
            entry = { 'method' => request.method, 'url' => VixenRuntime.text("#{scheme}://#{address}:#{port}#{request.path}"), 'status' => nil, 'duration_ms' => nil, 'error' => '' }
            VixenRuntime.add('http', entry, report)
            entry
          end
          started = VixenRuntime.now
          begin
            response = super
            VixenRuntime.quietly do
              call['status'] = response.code.to_i
              call['duration_ms'] = VixenRuntime.elapsed(started)
            end if call
            response
          rescue Exception => e # rubocop:disable Lint/RescueException
            VixenRuntime.quietly { call['error'] = VixenRuntime.text(e.message) } if call
            raise
          end
        end
      end)
    end

    def watch_logger
      return unless defined?(::Logger)

      @logger = true
      ::Logger.prepend(Module.new do
        # The app's arguments go on unchanged; a block is only ever called once, by Logger.
        def add(severity, message = nil, progname = nil, &block)
          report = VixenRuntime.current
          return super if report.nil? || severity.nil? || severity < 1 || severity < (level || 0)

          note = lambda do |said|
            VixenRuntime.quietly do
              names = %w[debug info warning error fatal unknown]
              shown = said.is_a?(Exception) ? "#{said.message} (#{said.class})" : said
              VixenRuntime.add('logs', { 'level' => names[severity] || 'unknown', 'message' => VixenRuntime.text(shown), 'context' => '' }, report)
            end
          end
          if message.nil? && block
            super(severity, message, progname) do
              said = block.call
              note.call(said)
              said
            end
          else
            note.call(message.nil? ? progname : message)
            super
          end
        end
      end)
    end
  end

  # p and pp: Ruby's dump().
  module Dumps
    private

    def p(*values)
      where = VixenRuntime.current && caller_locations(1, 1)&.first
      VixenRuntime.quietly do
        values.each { |value| VixenRuntime.add('dumps', { 'text' => VixenRuntime.text(value.inspect), 'source' => where ? "#{where.path}:#{where.lineno}" : '' }) }
      end if VixenRuntime.current
      super
    end

    def pp(*values)
      where = VixenRuntime.current && caller_locations(1, 1)&.first
      VixenRuntime.quietly do
        values.each { |value| VixenRuntime.add('dumps', { 'text' => VixenRuntime.text(value.inspect), 'source' => where ? "#{where.path}:#{where.lineno}" : '' }) }
      end if VixenRuntime.current
      super
    end
  end
end

VixenRuntime.quietly do
  if VixenRuntime.start
    Object.prepend(VixenRuntime::Dumps)
    # Rails and its libraries load later: look again after each file the app requires.
    module Kernel
      alias vixen_runtime_require require

      def require(name)
        loaded = vixen_runtime_require(name)
        VixenRuntime.watch
        loaded
      end
      private :require
    end
    VixenRuntime.watch
  end
end
