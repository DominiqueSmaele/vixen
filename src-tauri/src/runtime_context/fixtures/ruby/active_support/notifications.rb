# Just enough of ActiveSupport::Notifications for the reporter's tests.
module ActiveSupport
  module Notifications
    @subscribers = Hash.new { |hash, key| hash[key] = [] }

    def self.subscribe(name, &block)
      @subscribers[name] << block
    end

    def self.instrument(name, payload = {})
      started = Time.now
      result = yield if block_given?
      @subscribers[name].each { |block| block.call(name, started, Time.now, 'id', payload) }
      result
    end
  end
end
