module ApplicationCable
  class Connection < ActionCable::Connection::Base
    identified_by :actor_id

    # The cable is opened by the page of a signed-in user: the same header as every request.
    def connect
      self.actor_id = request.headers["x-kumi-actor"].to_s[/\A(\d+):/, 1]&.to_i || reject_unauthorized_connection
    end
  end
end
