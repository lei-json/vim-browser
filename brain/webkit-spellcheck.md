# WebKit spellchecking

WebKitGTK 2.54.5 can report spellchecking enabled with an empty language list. Set the checking languages before enabling it and inspect the list WebKit accepted. Enchant needs a matching dictionary. The GTK test `spellcheck_activates_a_dictionary` exercises the actual context.
