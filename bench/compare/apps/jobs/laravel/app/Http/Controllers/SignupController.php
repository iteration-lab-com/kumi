<?php

namespace App\Http\Controllers;

use App\Http\Requests\SignupRequest;
use App\Jobs\WelcomeAccount;
use App\Models\Account;
use Illuminate\Database\UniqueConstraintViolationException;
use Illuminate\Http\JsonResponse;
use Illuminate\Support\Facades\DB;

class SignupController extends Controller
{
    /**
     * Store a new account and queue its welcome mail, in one transaction.
     */
    public function store(SignupRequest $request): JsonResponse
    {
        try {
            $account = DB::transaction(function () use ($request) {
                $now = now()->getTimestampMs();
                $account = Account::create([...$request->validated(), 'created_ms' => $now, 'last_seen_ms' => $now, 'welcomed' => 0, 'dormant' => 0]);

                WelcomeAccount::dispatch($account);

                return $account;
            });
        } catch (UniqueConstraintViolationException) {
            return response()->json(['error' => 'taken'], 409);
        }

        return response()->json(['id' => $account->id]);
    }
}
