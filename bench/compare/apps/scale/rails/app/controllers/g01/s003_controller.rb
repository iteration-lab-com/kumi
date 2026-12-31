module G01
  # POST /g01/s003/:id: adjust a row in products and post the change to the ledger.
  class S003Controller < ApplicationController
    MIN_AMOUNT = -1003
    MAX_AMOUNT = 100003
    MAX_NOTE = 200

    def create
      amount, note = params[:amount], params[:note]
      raise ActionController::BadRequest, "amount: must be from #{MIN_AMOUNT} to #{MAX_AMOUNT}" unless amount.is_a?(Integer) && amount.between?(MIN_AMOUNT, MAX_AMOUNT)
      raise ActionController::BadRequest, "note: must be text of at most #{MAX_NOTE} characters" unless note.is_a?(String) && note.length <= MAX_NOTE
      return render json: { error: "zero_amount", message: "The change must not be zero." }, status: :unprocessable_content if amount.zero?

      product = entries = nil
      Product.transaction do
        product = Product.owned_by(actor_id).find(params[:id])
        product.update!(amount: product.amount + amount)
        LedgerEntry.create!(source: "products", ref_id: product.id, amount: amount, note: note)
        entries = LedgerEntry.of(product).count
      end
      render json: { id: product.id, total: product.amount, entries: entries }
    end
  end
end
