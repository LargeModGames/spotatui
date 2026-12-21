// The C entry of libspotatui_mobile.a; the symbols are in mobile/core/src/ios.rs.
char *spotatui_start(const char *files, const char *cache, char **error);
void spotatui_free(char *string);
char *spotatui_sign_in_youtube_music(const char *cookies, const char *user_agent);
void spotatui_cancel_youtube_music_sign_in(void);
