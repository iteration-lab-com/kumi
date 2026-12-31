module G00
  # POST /g00/s002/:id: adjust a row in customers and post the change to the ledger.
  class S002Controller < ApplicationController
    MIN_AMOUNT = -1002
    MAX_AMOUNT = 100002
    MAX_NOTE = 200

    def create
      amount, note = params[:amount], params[:note]
      raise ActionController::BadRequest, "amount: must be from #{MIN_AMOUNT} to #{MAX_AMOUNT}" unless amount.is_a?(Integer) && amount.between?(MIN_AMOUNT, MAX_AMOUNT)
      raise ActionController::BadRequest, "note: must be text of at most #{MAX_NOTE} characters" unless note.is_a?(String) && note.length <= MAX_NOTE
      return render json: { error: "zero_amount", message: "The change must not be zero." }, status: :unprocessable_content if amount.zero?

      customer = entries = nil
      Customer.transaction do
        customer = Customer.owned_by(actor_id).find(params[:id])
        customer.update!(amount: customer.amount + amount)
        LedgerEntry.create!(source: "customers", ref_id: customer.id, amount: amount, note: note)
        entries = LedgerEntry.of(customer).count
      end
      render json: { id: customer.id, total: customer.amount, entries: entries }
    end
  end
end
