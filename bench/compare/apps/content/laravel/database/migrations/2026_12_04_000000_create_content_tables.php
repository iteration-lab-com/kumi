<?php

use Illuminate\Database\Migrations\Migration;
use Illuminate\Database\Schema\Blueprint;
use Illuminate\Support\Facades\Schema;

return new class extends Migration
{
    /**
     * The tables of ../schema.sql, for development and the tests. The measured server opens a database that already has them.
     */
    public function up(): void
    {
        Schema::create('authors', function (Blueprint $table) {
            $table->id();
            $table->text('name');
            $table->text('bio');
        });

        Schema::create('articles', function (Blueprint $table) {
            $table->id();
            $table->text('slug')->unique();
            $table->foreignId('author_id')->constrained();
            $table->text('title');
            $table->text('title_key');
            $table->text('summary');
            $table->text('body');
            $table->integer('published_ms');
            $table->index(['author_id', 'id'], 'articles_author');
            $table->index(['title_key', 'id'], 'articles_title_key');
        });

        Schema::create('tags', function (Blueprint $table) {
            $table->id();
            $table->text('slug')->unique();
            $table->text('name');
        });

        Schema::create('article_tags', function (Blueprint $table) {
            $table->foreignId('tag_id')->constrained();
            $table->foreignId('article_id')->constrained();
            $table->primary(['tag_id', 'article_id']);
            $table->index(['article_id', 'tag_id'], 'article_tags_article');
        });
    }
};
