@extends('layouts.app')

@section('title', 'Invoice')

@section('content')
<h1>Invoice #{{ $invoice->id }} <span class="status">{{ $invoice->status }}</span></h1>
<p>{{ $invoice->customer_name }} <span class="muted">{{ $invoice->customer_email }}</span></p>
<table>
<tr><th>Description</th><th class="num">Qty</th><th class="num">Unit</th><th class="num">Amount</th></tr>
@foreach ($lines as $line)
<tr><td>{{ $line->description }}</td><td class="num">{{ $line->quantity }}</td><td class="num">@money($line->unit_price)</td><td class="num">@money($line->amount)</td></tr>
@endforeach
<tr><th colspan="3">Total</th><th class="num">@money($invoice->total)</th></tr>
</table>
@endsection
