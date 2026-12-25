import { NestFactory } from "@nestjs/core";
import { AppModule } from "./app.module";
import { router } from "./webhooks/webhooks.router";

async function bootstrap() {
  const app = await NestFactory.create(AppModule);
  app.use(router);
  await app.listen(3000);
}

bootstrap();
