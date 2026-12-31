module G01
  # POST /g01/s005/:id: adjust a row in payments and post the change to the ledger.
  class S005Controller < ApplicationController
    MIN_AMOUNT = -1005
    MAX_AMOUNT = 100005
    MAX_NOTE = 200

    def create
      amount, note = params[:amount], params[:note]
      raise ActionController::BadRequest, "amount: must be from #{MIN_AMOUNT} to #{MAX_AMOUNT}" unless amount.is_a?(Integer) && amount.between?(MIN_AMOUNT, MAX_AMOUNT)
      raise ActionController::BadRequest, "note: must be text of at most #{MAX_NOTE} characters" unless note.is_a?(String) && note.length <= MAX_NOTE
      return render json: { error: "zero_amount", message: "The change must not be zero." }, status: :unprocessable_content if amount.zero?

      payment = entries = nil
      Payment.transaction do
        payment = Payment.owned_by(actor_id).find(params[:id])
        payment.update!(amount: payment.amount + amount)
        LedgerEntry.create!(source: "payments", ref_id: payment.id, amount: amount, note: note)
        entries = LedgerEntry.of(payment).count
      end
      render json: { id: payment.id, total: payment.amount, entries: entries }
    end
  end
end
