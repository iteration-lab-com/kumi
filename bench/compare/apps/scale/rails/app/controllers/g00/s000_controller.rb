module G00
  # POST /g00/s000/:id: adjust a row in invoices and post the change to the ledger.
  class S000Controller < ApplicationController
    MIN_AMOUNT = -1000
    MAX_AMOUNT = 100000 # bench-edit
    MAX_NOTE = 200

    def create
      amount, note = params[:amount], params[:note]
      raise ActionController::BadRequest, "amount: must be from #{MIN_AMOUNT} to #{MAX_AMOUNT}" unless amount.is_a?(Integer) && amount.between?(MIN_AMOUNT, MAX_AMOUNT)
      raise ActionController::BadRequest, "note: must be text of at most #{MAX_NOTE} characters" unless note.is_a?(String) && note.length <= MAX_NOTE
      return render json: { error: "zero_amount", message: "The change must not be zero." }, status: :unprocessable_content if amount.zero?

      invoice = entries = nil
      Invoice.transaction do
        invoice = Invoice.owned_by(actor_id).find(params[:id])
        invoice.update!(amount: invoice.amount + amount)
        LedgerEntry.create!(source: "invoices", ref_id: invoice.id, amount: amount, note: note)
        entries = LedgerEntry.of(invoice).count
      end
      render json: { id: invoice.id, total: invoice.amount, entries: entries }
    end
  end
end
