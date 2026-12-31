module G01
  # POST /g01/s004/:id: adjust a row in orders and post the change to the ledger.
  class S004Controller < ApplicationController
    MIN_AMOUNT = -1004
    MAX_AMOUNT = 100004
    MAX_NOTE = 200

    def create
      amount, note = params[:amount], params[:note]
      raise ActionController::BadRequest, "amount: must be from #{MIN_AMOUNT} to #{MAX_AMOUNT}" unless amount.is_a?(Integer) && amount.between?(MIN_AMOUNT, MAX_AMOUNT)
      raise ActionController::BadRequest, "note: must be text of at most #{MAX_NOTE} characters" unless note.is_a?(String) && note.length <= MAX_NOTE
      return render json: { error: "zero_amount", message: "The change must not be zero." }, status: :unprocessable_content if amount.zero?

      order = entries = nil
      Order.transaction do
        order = Order.owned_by(actor_id).find(params[:id])
        order.update!(amount: order.amount + amount)
        LedgerEntry.create!(source: "orders", ref_id: order.id, amount: amount, note: note)
        entries = LedgerEntry.of(order).count
      end
      render json: { id: order.id, total: order.amount, entries: entries }
    end
  end
end
