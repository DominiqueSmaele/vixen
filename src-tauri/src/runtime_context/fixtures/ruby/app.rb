# A Rails-like request for the reporter's tests: the notifications Rails sends around one
# controller action that queries, enqueues a job, logs, dumps and calls another server.
require 'active_support/notifications'
require 'logger'
require 'net/http'

Job = Struct.new(:queue_name)
class SendReceipt < Job; end

notifications = ActiveSupport::Notifications
notifications.instrument('start_processing.action_controller', method: 'POST', path: '/checkout?step=pay')
notifications.instrument('sql.active_record', sql: 'SELECT * FROM orders WHERE id = ?', name: 'Order Load', type_casted_binds: [7])
notifications.instrument('enqueue.active_job', job: SendReceipt.new('mailers'))
Logger.new($stdout).error('Payment failed')
p(total: 1999)
Net::HTTP.post(URI("#{ENV['EXTERNAL_URL']}/charges"), '')
notifications.instrument('process_action.action_controller', controller: 'CheckoutController', action: 'pay', status: 422)
puts 'the action answered'
