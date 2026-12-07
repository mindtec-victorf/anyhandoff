# Versão para Windows: antivírus

Os `.exe` ainda não são assinados. Até a assinatura entrar no workflow de release, o Norton e o Defender podem barrar uma versão nova só por ela ser rara.

Depois de publicar cada versão:

1. Baixe os 5 `.exe` da release.
2. Envie cada um como falso positivo:
   - Microsoft Defender: https://www.microsoft.com/en-us/wdsi/filesubmission (escolha "Software developer").
   - Norton: https://submit.norton.com/ (escolha "False positive").
3. Anote o número de cada envio na descrição da release.

Cada `.exe` leva nas propriedades a empresa IF Soluções, o produto Handoff e a versão do crate. O `winres.rs` grava isso no build.
